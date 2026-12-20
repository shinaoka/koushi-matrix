//! #2545 stage 3: headless proof of the Core display demand transitions in
//! `docs/architecture/state-machine.md#display-media-demand-and-release-2545`.
//!
//! Fixed inputs and fakes only: a fake projection validates sources, a fake
//! executor settles tasks by hand, time is a `Duration` the test advances. No
//! Matrix, network, LLM or renderer.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use koushi_core::display_demand::{
    AttachmentId, ConnectionId, DISPLAY_PINNED_BYTES_MAX, DISPLAY_PREVIEW_ENTRY_MAX_BYTES,
    DISPLAY_TASKS_ACTIVE_MAX, DISPLAY_TASKS_UNSETTLED_MAX, DemandCounts, DemandEffect, DemandEntry,
    DemandError, DemandSourceValidator, DisplayDemandLedger, DisplayPurpose, EntryRefusal,
    HandleKind, Invalidation, JobId, MediaFacts, MediaShape, OpenOutcome,
    PDF_AUTO_THUMBNAIL_MAX_BYTES, PDF_THUMBNAIL_JOB_RESERVED_BYTES, PaneId, Rendition,
    SettledReason, SlotKey, SourceValidity, SourceVersion, TIMELINE_DEMAND_SET_ENTRIES_MAX,
    TIMELINE_DEMAND_VIEW_EXPIRY, TIMELINE_DEMAND_VIEWS_MAX, TaskOutcome, ViewId, ViewScope,
    WorkKey, pdf_thumbnail_canvas_pixel_budget, select_rendition,
};
use koushi_protocol::{AccountKey, TimelineKey};

const MIB: u64 = 1024 * 1024;
const T0: Duration = Duration::from_secs(1_000);

/// Fake projection: every source is valid unless listed.
#[derive(Default)]
struct FakeProjection {
    redacted: BTreeSet<String>,
    /// Current revision per edited event; older revisions are `Replaced`.
    current: Vec<(String, u64)>,
    /// Media facts per event; a lossy plaintext still image otherwise.
    facts: BTreeMap<String, MediaFacts>,
}

impl FakeProjection {
    fn validity(&self, source: &SourceVersion) -> SourceValidity {
        if self.redacted.contains(&source.event_id) {
            return SourceValidity::Redacted;
        }
        match self
            .current
            .iter()
            .find(|(event, _)| *event == source.event_id)
        {
            Some((_, revision)) if *revision != source.revision => SourceValidity::Replaced,
            _ => SourceValidity::Valid,
        }
    }
}

impl DemandSourceValidator for FakeProjection {
    fn validate_entry(&self, _: &TimelineKey, row: &str, source: &SourceVersion) -> SourceValidity {
        if row.starts_with("unknown") {
            return SourceValidity::Unknown;
        }
        self.validity(source)
    }

    fn validate_open(&self, source: &SourceVersion) -> SourceValidity {
        self.validity(source)
    }

    fn media_facts(&self, source: &SourceVersion) -> MediaFacts {
        self.facts
            .get(&source.event_id)
            .copied()
            .unwrap_or_default()
    }
}

fn timeline(room: &str) -> TimelineKey {
    TimelineKey::room(AccountKey("@alice:example.invalid".to_owned()), room)
}

fn scope(connection: u64, pane: u64, room: &str) -> ViewScope {
    ViewScope {
        connection: ConnectionId(connection),
        pane: PaneId(pane),
        surface: koushi_core::display_demand::DisplaySurface::Timeline,
        timeline: timeline(room),
        actor_generation: 1,
        timeline_generation: 1,
    }
}

fn entry(row: &str, attachment: u64, event: &str, purpose: DisplayPurpose) -> DemandEntry {
    DemandEntry {
        slot: SlotKey::new(row, "media"),
        attachment: AttachmentId(attachment),
        source: SourceVersion::new(event, 1),
        purpose,
    }
}

fn inline(row: &str, attachment: u64) -> DemandEntry {
    entry(
        row,
        attachment,
        &format!("$media-{row}"),
        DisplayPurpose::InlineMedia,
    )
}

fn quote(row: &str, attachment: u64, quoted: &str) -> DemandEntry {
    DemandEntry {
        slot: SlotKey::new(row, "quote"),
        ..entry(row, attachment, quoted, DisplayPurpose::QuoteThumbnail)
    }
}

fn work(entry: &DemandEntry) -> WorkKey {
    WorkKey {
        source: entry.source.clone(),
        rendition: entry.purpose.rendition(),
    }
}

fn started(effects: &[DemandEffect]) -> Vec<(JobId, WorkKey)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            DemandEffect::StartTask { job, work } => Some((*job, work.clone())),
            _ => None,
        })
        .collect()
}

fn cancelled(effects: &[DemandEffect]) -> Vec<JobId> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            DemandEffect::CancelTask { job } => Some(*job),
            _ => None,
        })
        .collect()
}

/// A settled checkpoint with one open view and nothing else.
fn open_view_only() -> DemandCounts {
    DemandCounts {
        views: 1,
        ..DemandCounts::default()
    }
}

fn published(bytes: u64, digest: u64) -> TaskOutcome {
    TaskOutcome::Published { bytes, digest }
}

struct Harness {
    ledger: DisplayDemandLedger,
    projection: FakeProjection,
    revision: u64,
}

impl Harness {
    fn new() -> Self {
        Self {
            ledger: DisplayDemandLedger::new(),
            projection: FakeProjection::default(),
            revision: 0,
        }
    }

    fn open(&mut self, connection: u64, pane: u64, room: &str) -> ViewId {
        self.ledger
            .open_view(scope(connection, pane, room), T0)
            .expect("view opens below the cap")
    }

    fn replace(&mut self, view: ViewId, entries: Vec<DemandEntry>) -> Result<(), DemandError> {
        self.revision += 1;
        self.replace_at(view, self.revision, entries)
    }

    fn replace_at(
        &mut self,
        view: ViewId,
        revision: u64,
        entries: Vec<DemandEntry>,
    ) -> Result<(), DemandError> {
        self.ledger
            .replace_demand(view, 1, 1, revision, entries, &self.projection, T0)
            .map(|_| ())
    }

    /// Fake executor: settle every started task as published and every
    /// cancelled one as cancelled, until nothing is left to run.
    fn settle(&mut self) -> Vec<DemandEffect> {
        let mut all = Vec::new();
        loop {
            let effects = self.ledger.take_effects();
            if effects.is_empty() {
                return all;
            }
            for effect in &effects {
                match effect {
                    DemandEffect::StartTask { job, .. } => {
                        self.ledger.complete_task(*job, published(1024, job.0));
                    }
                    DemandEffect::CancelTask { job } => {
                        self.ledger.complete_task(*job, TaskOutcome::Cancelled);
                    }
                    _ => {}
                }
            }
            all.extend(effects);
        }
    }

    fn counts(&self) -> DemandCounts {
        self.ledger.counts()
    }
}

// ----- constants ------------------------------------------------------------

#[test]
fn limits_have_the_contract_values() {
    assert_eq!(TIMELINE_DEMAND_VIEWS_MAX, 8);
    assert_eq!(TIMELINE_DEMAND_SET_ENTRIES_MAX, 256);
    assert_eq!(DISPLAY_TASKS_ACTIVE_MAX, 6);
    assert_eq!(DISPLAY_TASKS_UNSETTLED_MAX, 16);
    assert_eq!(DISPLAY_PREVIEW_ENTRY_MAX_BYTES, 4 * MIB);
    assert_eq!(DISPLAY_PINNED_BYTES_MAX, 256 * MIB);
    assert_eq!(PDF_THUMBNAIL_JOB_RESERVED_BYTES, 16 * MIB);
    assert_eq!(TIMELINE_DEMAND_VIEW_EXPIRY, Duration::from_secs(60));
    assert_eq!(PDF_AUTO_THUMBNAIL_MAX_BYTES, 8 * MIB);
}

#[test]
fn pdf_thumbnail_canvas_fits_the_reservation_at_the_source_cap() {
    for source in [0, 1, MIB, PDF_AUTO_THUMBNAIL_MAX_BYTES] {
        let pixels = pdf_thumbnail_canvas_pixel_budget(source).expect("source within the cap");
        assert!(source + pixels * 4 <= PDF_THUMBNAIL_JOB_RESERVED_BYTES);
    }
    assert_eq!(
        pdf_thumbnail_canvas_pixel_budget(PDF_AUTO_THUMBNAIL_MAX_BYTES),
        Some(2 * MIB)
    );
    assert_eq!(pdf_thumbnail_canvas_pixel_budget(0), Some(4 * MIB));
    assert_eq!(
        pdf_thumbnail_canvas_pixel_budget(PDF_AUTO_THUMBNAIL_MAX_BYTES + 1),
        None,
        "a larger PDF is not loaded automatically"
    );
}

#[test]
fn a_thumbnail_rendition_is_selected_whenever_one_exists() {
    // A lossy plaintext still image never uses the original: every purpose
    // gets its thumbnail rendition ("do not use the original when a
    // thumbnail rendition exists").
    let still = MediaFacts::default();
    for (purpose, rendition) in [
        (DisplayPurpose::InlineMedia, Rendition::InlineThumbnail),
        (DisplayPurpose::QuoteThumbnail, Rendition::QuoteThumbnail),
        (DisplayPurpose::FilePreview, Rendition::BoundedPreview),
        (DisplayPurpose::Avatar, Rendition::Thumbnail),
        (DisplayPurpose::LinkPreview, Rendition::Thumbnail),
        (DisplayPurpose::ReceiptImage, Rendition::Thumbnail),
    ] {
        assert_eq!(select_rendition(purpose, &still), rendition);
        assert_eq!(purpose.rendition(), rendition);
        assert!(!rendition.is_original());
    }
    // Purposes without an original-derived variant never select one, even
    // for media that would be inline originals.
    let animated = MediaFacts {
        shape: MediaShape::Animated,
        ..MediaFacts::default()
    };
    for purpose in [
        DisplayPurpose::FilePreview,
        DisplayPurpose::Avatar,
        DisplayPurpose::LinkPreview,
        DisplayPurpose::ReceiptImage,
    ] {
        assert!(!select_rendition(purpose, &animated).is_original());
    }
}

// ----- views ----------------------------------------------------------------

#[test]
fn views_max_admits_the_eighth_view_and_refuses_the_ninth() {
    let mut h = Harness::new();
    let views: Vec<ViewId> = (0..TIMELINE_DEMAND_VIEWS_MAX as u64)
        .map(|pane| h.open(1, pane, "!room:example.invalid"))
        .collect();
    assert_eq!(
        h.ledger
            .open_view(scope(1, 99, "!room:example.invalid"), T0),
        Err(DemandError::ViewCapacity)
    );
    assert!(
        views.iter().all(|view| h.ledger.view_live(*view)),
        "no live view is retired to make room"
    );
    // Another connection has its own cap.
    h.open(2, 0, "!room:example.invalid");
    // Retiring one of its own views lets the renderer retry.
    assert!(h.ledger.close_view(views[0]));
    h.open(1, 99, "!room:example.invalid");
}

#[test]
fn a_pane_holds_one_view_per_timeline_and_panes_may_share_a_timeline() {
    let mut h = Harness::new();
    h.open(1, 0, "!a:example.invalid");
    assert_eq!(
        h.ledger.open_view(scope(1, 0, "!a:example.invalid"), T0),
        Err(DemandError::PaneViewExists)
    );
    h.open(1, 1, "!a:example.invalid");
    h.open(1, 0, "!b:example.invalid");
}

#[test]
fn concurrent_panes_on_one_timeline_share_work_and_release_independently() {
    let mut h = Harness::new();
    let left = h.open(1, 0, "!a:example.invalid");
    let right = h.open(1, 1, "!a:example.invalid");
    let a = quote("$reply-1", 1, "$image");
    let b = quote("$reply-1", 7, "$image");
    h.replace(left, vec![a.clone()]).unwrap();
    h.replace(right, vec![b]).unwrap();
    let effects = h.settle();
    assert_eq!(started(&effects).len(), 1, "one shared request");
    assert_eq!(h.ledger.consumers_of(&work(&a)), 2);
    assert!(h.ledger.close_view(left));
    assert_eq!(h.ledger.consumers_of(&work(&a)), 1);
    assert!(
        h.ledger.is_ready(&work(&a)),
        "the other pane keeps its grant and ready ref"
    );
}

// ----- replace demand ----------------------------------------------------

#[test]
fn two_visible_quotes_of_one_image_share_one_request_and_release_with_the_last() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let first = quote("$reply-1", 1, "$image");
    let second = quote("$reply-2", 2, "$image");
    h.replace(view, vec![first.clone(), second.clone()])
        .unwrap();
    let effects = h.ledger.take_effects();
    let starts = started(&effects);
    assert_eq!(starts.len(), 1, "one shared request for two consumers");
    assert_eq!(h.ledger.consumers_of(&work(&first)), 2);

    // The first reply leaves the viewport: the second still uses the work.
    h.replace(view, vec![second.clone()]).unwrap();
    assert!(cancelled(&h.ledger.take_effects()).is_empty());
    assert_eq!(h.ledger.consumers_of(&work(&first)), 1);

    // The second leaves: the last grant goes, cancellation is signalled and
    // the acknowledgement does not wait for it.
    h.replace(view, vec![]).unwrap();
    assert_eq!(cancelled(&h.ledger.take_effects()), vec![starts[0].0]);
    assert_eq!(h.counts().live_grants, 0);
    assert_eq!(h.counts().retiring_tasks, 1);

    // Late success after exit is dropped: no ready ref, no cache entry.
    assert!(!h.ledger.complete_task(starts[0].0, published(1024, 1)));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::DiscardStaging { job: starts[0].0 }]
    );
    assert_eq!(h.counts(), open_view_only());
}

#[test]
fn a_late_failure_after_exit_changes_nothing() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    h.replace(view, vec![inline("$r1", 1)]).unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    h.replace(view, vec![]).unwrap();
    h.ledger.take_effects();
    assert!(!h.ledger.complete_task(job, TaskOutcome::Failed));
    assert!(
        h.ledger.take_effects().is_empty(),
        "visibility loss is not a failed download"
    );
    assert_eq!(h.counts(), open_view_only());
}

#[test]
fn exit_and_reentry_before_acknowledgement_takes_a_fresh_grant_and_job() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let first = inline("$r1", 1);
    h.replace(view, vec![first.clone()]).unwrap();
    h.replace(view, vec![]).unwrap();
    let reentry = inline("$r1", 2);
    h.replace(view, vec![reentry.clone()]).unwrap();
    let effects = h.ledger.take_effects();
    let starts = started(&effects);
    assert_eq!(
        starts.len(),
        2,
        "the re-added slot gets a new job, not the retiring one"
    );
    assert_eq!(cancelled(&effects), vec![starts[0].0]);
    assert_eq!(
        h.ledger.granted(view),
        vec![(reentry.slot.clone(), AttachmentId(2))]
    );

    // The old job's completion is fenced; the new one attaches.
    assert!(!h.ledger.complete_task(starts[0].0, published(10, 1)));
    assert!(h.ledger.complete_task(starts[1].0, published(10, 2)));
    assert!(h.ledger.is_ready(&work(&reentry)));
    assert_eq!(h.counts().retiring_tasks, 0);
}

#[test]
fn a_new_attachment_for_the_same_slot_is_a_fresh_grant() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    h.replace(view, vec![inline("$r1", 1)]).unwrap();
    h.settle();
    // Remount into a new instance: same slot, new attachment ID. The cache
    // entry validated earlier may satisfy it.
    h.replace(view, vec![inline("$r1", 2)]).unwrap();
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::WithdrawReady {
        work: work(&inline("$r1", 1))
    }));
    assert!(effects.contains(&DemandEffect::ReadyPublished {
        work: work(&inline("$r1", 2)),
        from_cache: true
    }));
    assert!(started(&effects).is_empty());
}

#[test]
fn unchanged_slots_keep_their_grant() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    h.replace(view, vec![inline("$r1", 1)]).unwrap();
    let first = started(&h.ledger.take_effects());
    h.replace(view, vec![inline("$r1", 1), inline("$r2", 2)])
        .unwrap();
    let effects = h.ledger.take_effects();
    assert!(cancelled(&effects).is_empty());
    assert_eq!(
        started(&effects).len(),
        1,
        "only the added slot starts work"
    );
    assert_eq!(h.ledger.job_of(&work(&inline("$r1", 1))), Some(first[0].0));
}

#[test]
fn duplicate_older_and_conflicting_revisions() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    h.replace_at(view, 5, vec![inline("$r1", 1)]).unwrap();
    h.ledger.take_effects();

    let replay = h
        .ledger
        .replace_demand(view, 1, 1, 5, vec![inline("$r1", 1)], &h.projection, T0)
        .unwrap();
    assert!(
        replay.replayed,
        "a lost acknowledgement permits an identical replay"
    );
    assert!(h.ledger.take_effects().is_empty());

    assert_eq!(
        h.replace_at(view, 4, vec![]),
        Err(DemandError::StaleRevision)
    );
    assert_eq!(
        h.replace_at(view, 5, vec![inline("$r2", 1)]),
        Err(DemandError::ConflictingRevision)
    );
    assert_eq!(
        h.ledger.granted(view),
        vec![(SlotKey::new("$r1", "media"), AttachmentId(1))],
        "a rejected revision leaves the accepted set unchanged"
    );
    assert!(h.ledger.take_effects().is_empty());
}

#[test]
fn stale_generations_are_rejected_and_generation_change_retires_only_old_views() {
    let mut h = Harness::new();
    let old = h.open(1, 0, "!a:example.invalid");
    let other = h.open(1, 1, "!b:example.invalid");
    h.replace(old, vec![inline("$r1", 1)]).unwrap();
    h.replace(other, vec![inline("$r2", 1)]).unwrap();
    assert_eq!(
        h.ledger
            .replace_demand(old, 2, 1, 99, vec![], &h.projection, T0)
            .unwrap_err(),
        DemandError::StaleGeneration
    );
    let retired = h
        .ledger
        .generation_changed(&timeline("!a:example.invalid"), 1, 2);
    assert_eq!(retired, vec![old]);
    assert_eq!(h.replace(old, vec![]), Err(DemandError::ViewRetired));
    assert_eq!(
        h.ledger.granted(other).len(),
        1,
        "other views keep their grants"
    );
    assert_eq!(
        h.replace(ViewId(999), vec![]),
        Err(DemandError::UnknownView)
    );
}

#[test]
fn invalid_and_duplicate_entries_hold_no_grant() {
    let mut h = Harness::new();
    h.projection.redacted.insert("$media-$gone".to_owned());
    let view = h.open(1, 0, "!a:example.invalid");
    let ack = h
        .ledger
        .replace_demand(
            view,
            1,
            1,
            1,
            vec![
                inline("$r1", 1),
                inline("$r1", 2),
                inline("$gone", 3),
                inline("unknown-row", 4),
            ],
            &h.projection,
            T0,
        )
        .unwrap();
    assert_eq!(
        ack.refused,
        vec![
            (SlotKey::new("$r1", "media"), EntryRefusal::DuplicateSlot),
            (
                SlotKey::new("$gone", "media"),
                EntryRefusal::Invalid(SourceValidity::Redacted)
            ),
            (
                SlotKey::new("unknown-row", "media"),
                EntryRefusal::Invalid(SourceValidity::Unknown)
            ),
        ]
    );
    assert_eq!(
        h.ledger.granted(view),
        vec![(SlotKey::new("$r1", "media"), AttachmentId(1))]
    );
}

// ----- set size cap -------------------------------------------------------

#[test]
fn set_entries_max_accepts_256_and_rejects_257_by_installing_the_empty_set() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let full: Vec<DemandEntry> = (0..TIMELINE_DEMAND_SET_ENTRIES_MAX)
        .map(|row| inline(&format!("$r{row}"), row as u64))
        .collect();
    h.replace(view, full.clone()).unwrap();
    h.settle();
    assert_eq!(h.counts().live_grants, TIMELINE_DEMAND_SET_ENTRIES_MAX);

    // A steady viewport with more visible slots than the cap; the renderer
    // defect sends 257 entries.
    let mut oversized = full.clone();
    oversized.push(inline("$r256", 256));
    h.revision += 1;
    let revision = h.revision;
    assert_eq!(
        h.replace_at(view, revision, oversized.clone()),
        Err(DemandError::DemandSetTooLarge)
    );
    let counts = h.counts();
    assert_eq!(
        counts.live_grants, 0,
        "departed grants and pins are released"
    );
    assert_eq!(counts.pinned_bytes, 0);
    assert_eq!(counts.works, 0);
    // Replaying the same oversized revision gives the same answer; another
    // payload for it conflicts.
    assert_eq!(
        h.replace_at(view, revision, oversized),
        Err(DemandError::DemandSetTooLarge)
    );
    assert_eq!(
        h.replace_at(view, revision, vec![]),
        Err(DemandError::ConflictingRevision)
    );

    // The capped set restores demand under fresh grants (cache hits allowed).
    let capped: Vec<DemandEntry> = full
        .iter()
        .map(|entry| DemandEntry {
            attachment: AttachmentId(entry.attachment.0 + 1_000),
            ..entry.clone()
        })
        .collect();
    h.replace(view, capped).unwrap();
    h.settle();
    assert_eq!(h.counts().live_grants, TIMELINE_DEMAND_SET_ENTRIES_MAX);
    assert_eq!(h.counts().ready_works, TIMELINE_DEMAND_SET_ENTRIES_MAX);
}

#[test]
fn a_capped_set_releases_a_still_visible_attached_slot_until_room_returns() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let tail = inline("$tail", 1);
    h.replace(view, vec![tail.clone()]).unwrap();
    h.settle();
    assert!(h.ledger.is_ready(&work(&tail)));
    // 256 new slots above it push it out of the demanded set.
    let mut set: Vec<DemandEntry> = (0..TIMELINE_DEMAND_SET_ENTRIES_MAX)
        .map(|row| inline(&format!("$r{row}"), 10 + row as u64))
        .collect();
    h.replace(view, set.clone()).unwrap();
    let effects = h.settle();
    assert!(effects.contains(&DemandEffect::WithdrawReady { work: work(&tail) }));
    assert_eq!(h.ledger.consumers_of(&work(&tail)), 0);
    // Room returns: fresh attachment ID, fresh grant.
    set.truncate(TIMELINE_DEMAND_SET_ENTRIES_MAX - 1);
    set.push(inline("$tail", 2));
    h.replace(view, set).unwrap();
    h.settle();
    assert!(
        h.ledger
            .granted(view)
            .contains(&(tail.slot.clone(), AttachmentId(2)))
    );
}

// ----- task accounting ----------------------------------------------------

#[test]
fn active_tasks_max_starts_six_and_defers_the_seventh() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let set: Vec<DemandEntry> = (0..=DISPLAY_TASKS_ACTIVE_MAX)
        .map(|row| inline(&format!("$r{row}"), row as u64))
        .collect();
    h.replace(view, set.clone()).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), DISPLAY_TASKS_ACTIVE_MAX);
    assert!(h.ledger.is_deferred(&work(&set[DISPLAY_TASKS_ACTIVE_MAX])));
    h.ledger.complete_task(starts[0].0, published(10, 0));
    let next = started(&h.ledger.take_effects());
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].1, work(&set[DISPLAY_TASKS_ACTIVE_MAX]));
}

#[test]
fn saturation_then_simultaneous_exits_and_close_never_exceed_the_retiring_cap() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let side = h.open(1, 1, "!b:example.invalid");
    let batch = |prefix: &str, base: u64| -> Vec<DemandEntry> {
        (0..10)
            .map(|row| inline(&format!("${prefix}{row}"), base + row))
            .collect()
    };

    // Six active tasks; one enters a non-cancellable phase.
    h.replace(view, batch("a", 0)).unwrap();
    let first = started(&h.ledger.take_effects());
    assert_eq!(first.len(), DISPLAY_TASKS_ACTIVE_MAX);
    h.ledger.set_job_cancellable(first[0].0, false);

    // Exit: all six retire at once, without waiting.
    h.replace(view, batch("b", 100)).unwrap();
    let effects = h.ledger.take_effects();
    let mut expected: Vec<JobId> = first[1..].iter().map(|(job, _)| *job).collect();
    expected.sort();
    let mut got = cancelled(&effects);
    got.sort();
    assert_eq!(
        got, expected,
        "a non-cancellable task retires without a cancel signal"
    );
    assert_eq!(started(&effects).len(), DISPLAY_TASKS_ACTIVE_MAX);
    assert_eq!(h.counts().retiring_tasks, 6);
    assert_eq!(h.counts().active_tasks, 6);

    // Another exit: twelve retiring, only four more may start (16 unsettled).
    h.replace(view, batch("c", 300)).unwrap();
    assert_eq!(started(&h.ledger.take_effects()).len(), 4);
    assert_eq!(h.counts().retiring_tasks, 12);
    assert_eq!(
        h.counts().active_tasks + h.counts().retiring_tasks,
        DISPLAY_TASKS_UNSETTLED_MAX
    );

    // A side view's demand stays deferred.
    h.replace(side, batch("s", 200)).unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert_eq!(h.counts().deferred_works, 6 + 10);

    // Simultaneous exits and a close in one step: every grant goes, the
    // acknowledgement returns, retiring work stays at the cap.
    h.replace(view, vec![]).unwrap();
    assert!(h.ledger.close_view(side));
    let counts = h.counts();
    assert_eq!(counts.live_grants, 0);
    assert_eq!(counts.active_tasks, 0);
    assert_eq!(counts.retiring_tasks, DISPLAY_TASKS_UNSETTLED_MAX);
    assert!(started(&h.ledger.take_effects()).is_empty());
    // Retiring work holds its place until it settles (including the
    // non-cancellable one).
    for job in 0..DISPLAY_TASKS_UNSETTLED_MAX as u64 {
        h.ledger.complete_task(JobId(job), TaskOutcome::Cancelled);
    }
    assert_eq!(h.counts(), open_view_only());
}

#[test]
fn unsettled_max_defers_new_work_while_retiring_tasks_hold_places() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    // Fill 16 unsettled places: 6 + 6 + 4 by rotating demand.
    for round in 0..3_u64 {
        let set: Vec<DemandEntry> = (0..6)
            .map(|row| inline(&format!("$x{round}-{row}"), round * 10 + row))
            .collect();
        h.replace(view, set).unwrap();
    }
    h.ledger.take_effects();
    assert_eq!(h.counts().active_tasks + h.counts().retiring_tasks, 16);
    assert_eq!(h.counts().active_tasks, 4);
    assert_eq!(h.counts().deferred_works, 2);
    // A retiring task settles: exactly one deferred entry starts.
    h.ledger.complete_task(JobId(0), TaskOutcome::Cancelled);
    assert_eq!(started(&h.ledger.take_effects()).len(), 1);
}

#[test]
fn deferred_demand_starts_in_the_account_wide_order() {
    let mut h = Harness::new();
    // Six interim consumers occupy every active place.
    for n in 0..6 {
        h.ledger
            .request_interim(
                SourceVersion::new(format!("$fill{n}"), 1),
                DisplayPurpose::Avatar,
                &MediaFacts::default(),
            )
            .unwrap();
    }
    let filler_jobs = started(&h.ledger.take_effects());
    assert_eq!(filler_jobs.len(), 6);
    let older = h.open(1, 0, "!a:example.invalid");
    let newer = h.open(1, 1, "!b:example.invalid");
    h.replace(older, vec![inline("$a1", 1), inline("$a2", 2)])
        .unwrap();
    h.replace(newer, vec![inline("$b1", 3), inline("$b2", 4)])
        .unwrap();
    let late = h
        .ledger
        .request_interim(
            SourceVersion::new("$i1", 1),
            DisplayPurpose::Avatar,
            &MediaFacts::default(),
        )
        .unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());

    let mut order = Vec::new();
    for (job, _) in &filler_jobs[..5] {
        h.ledger.complete_task(*job, published(10, 0));
        order.extend(
            started(&h.ledger.take_effects())
                .into_iter()
                .map(|(_, work)| work.source.event_id),
        );
    }
    assert_eq!(
        order,
        vec![
            "$media-$b1",
            "$media-$a1",
            "$i1",
            "$media-$b2",
            "$media-$a2"
        ],
        "newest view first, one entry per view per pass, interim after the views"
    );
    assert!(h.ledger.release_interim(late));
    assert!(!h.ledger.release_interim(late));
}

#[test]
fn a_released_interim_consumer_drops_its_deferred_entry() {
    let mut h = Harness::new();
    for n in 0..6 {
        h.ledger
            .request_interim(
                SourceVersion::new(format!("$fill{n}"), 1),
                DisplayPurpose::Avatar,
                &MediaFacts::default(),
            )
            .unwrap();
    }
    h.ledger.take_effects();
    let waiting = h
        .ledger
        .request_interim(
            SourceVersion::new("$waiting", 1),
            DisplayPurpose::LinkPreview,
            &MediaFacts::default(),
        )
        .unwrap();
    assert_eq!(h.counts().deferred_works, 1);
    h.ledger.release_interim(waiting);
    assert_eq!(h.counts().deferred_works, 0);
    assert_eq!(h.counts().interim_consumers, 6);
}

// ----- byte accounting ----------------------------------------------------

#[test]
fn preview_entry_max_bytes_accepts_4_mib_and_refuses_one_byte_more() {
    // A generated preview with no original fallback (file preview): one byte
    // over the cap settles `TooLarge`.
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let fits = entry("$fits", 1, "$fits", DisplayPurpose::FilePreview);
    let large = entry("$large", 2, "$large", DisplayPurpose::FilePreview);
    h.replace(view, vec![fits.clone(), large.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    h.ledger
        .complete_task(starts[0].0, published(DISPLAY_PREVIEW_ENTRY_MAX_BYTES, 1));
    h.ledger.complete_task(
        starts[1].0,
        published(DISPLAY_PREVIEW_ENTRY_MAX_BYTES + 1, 2),
    );
    let effects = h.ledger.take_effects();
    assert!(h.ledger.is_ready(&work(&fits)));
    assert!(effects.contains(&DemandEffect::WorkSettled {
        work: work(&large),
        reason: SettledReason::TooLarge
    }));
    assert!(effects.contains(&DemandEffect::DiscardStaging { job: starts[1].0 }));
    assert_eq!(h.ledger.cache_digest(&work(&large)), None);
}

#[test]
fn pinned_bytes_max_admits_up_to_256_mib_then_defers_tasks_and_cache_hits() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    // A cached entry from an earlier visit, now unpinned.
    let cached = inline("$cached", 900);
    h.replace(view, vec![cached.clone()]).unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    h.ledger.complete_task(job, published(MIB, 77));
    h.replace(view, vec![]).unwrap();
    h.ledger.take_effects();

    let per_entry = DISPLAY_PREVIEW_ENTRY_MAX_BYTES;
    let fit = (DISPLAY_PINNED_BYTES_MAX / per_entry) as usize;
    let mut set: Vec<DemandEntry> = (0..=fit)
        .map(|row| inline(&format!("$p{row}"), row as u64))
        .collect();
    h.replace(view, set.clone()).unwrap();
    loop {
        let starts = started(&h.ledger.take_effects());
        if starts.is_empty() {
            break;
        }
        for (job, _) in starts {
            h.ledger.complete_task(job, published(per_entry, job.0));
        }
    }
    let counts = h.counts();
    assert_eq!(
        counts.ready_works, fit,
        "the admission that reaches the limit succeeds"
    );
    assert_eq!(counts.pinned_bytes, DISPLAY_PINNED_BYTES_MAX);
    assert!(
        h.ledger.is_deferred(&work(&set[fit])),
        "the next start waits"
    );

    // The cached entry is not pinned without headroom either.
    set.push(DemandEntry {
        attachment: AttachmentId(901),
        ..cached.clone()
    });
    h.replace(view, set.clone()).unwrap();
    assert!(h.ledger.take_effects().is_empty());
    assert!(h.ledger.is_deferred(&work(&cached)));

    // Releasing one pinned slot frees 4 MiB: the next entry in order starts
    // and reserves it, so the cache hit still waits.
    set.remove(0);
    h.replace(view, set).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 1);
    assert!(h.ledger.is_deferred(&work(&cached)));
    // It publishes 3 MiB: the 1 MiB hit now fits and is pinned.
    h.ledger.complete_task(starts[0].0, published(3 * MIB, 1));
    assert!(
        h.ledger
            .take_effects()
            .contains(&DemandEffect::ReadyPublished {
                work: work(&cached),
                from_cache: true
            })
    );
    assert_eq!(h.counts().pinned_bytes, DISPLAY_PINNED_BYTES_MAX);
}

// ----- expiry, close, connection, logout ------------------------------------

#[test]
fn a_lost_close_expires_at_the_boundary_and_a_late_close_is_inert() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    h.replace(view, vec![inline("$r1", 1)]).unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    let just_before = T0 + TIMELINE_DEMAND_VIEW_EXPIRY - Duration::from_millis(1);
    assert!(h.ledger.expire(just_before).is_empty());
    assert_eq!(
        h.ledger.expire(T0 + TIMELINE_DEMAND_VIEW_EXPIRY),
        vec![view]
    );
    assert_eq!(cancelled(&h.ledger.take_effects()), vec![job]);
    assert_eq!(h.counts().live_grants, 0);

    // A replacement view on the same pane, and an accepted save elsewhere.
    let replacement = h.open(1, 0, "!a:example.invalid");
    h.replace(replacement, vec![inline("$r1", 2)]).unwrap();
    let save = match h.ledger.open_explicit(
        HandleKind::Save,
        &SourceVersion::new("$doc", 1),
        &h.projection,
    ) {
        OpenOutcome::Handle { handle, .. } => handle,
        other => panic!("save opens: {other:?}"),
    };
    assert!(!h.ledger.close_view(view), "a late close is a no-op");
    assert!(h.ledger.view_live(replacement));
    assert_eq!(h.ledger.handle_kind(save), Some(HandleKind::Save));
    assert_eq!(
        h.replace_at(view, 99, vec![]),
        Err(DemandError::ViewRetired)
    );
}

#[test]
fn renewal_postpones_expiry() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    h.ledger.renew(view, T0 + Duration::from_secs(30)).unwrap();
    assert!(h.ledger.expire(T0 + TIMELINE_DEMAND_VIEW_EXPIRY).is_empty());
    assert_eq!(
        h.ledger
            .expire(T0 + Duration::from_secs(30) + TIMELINE_DEMAND_VIEW_EXPIRY),
        vec![view]
    );
}

#[test]
fn connection_loss_retires_only_that_connections_views() {
    let mut h = Harness::new();
    let lost = h.open(1, 0, "!a:example.invalid");
    let kept = h.open(2, 0, "!a:example.invalid");
    h.replace(lost, vec![inline("$r1", 1)]).unwrap();
    h.replace(kept, vec![inline("$r2", 1)]).unwrap();
    h.settle();
    assert_eq!(h.ledger.connection_lost(ConnectionId(1)), vec![lost]);
    assert_eq!(h.ledger.granted(kept).len(), 1);
    assert_eq!(h.counts().ready_works, 1);
    // Reconnection: a fresh view and a full set.
    let fresh = h.open(1, 0, "!a:example.invalid");
    h.replace(fresh, vec![inline("$r1", 5)]).unwrap();
    assert_eq!(h.ledger.granted(fresh).len(), 1);
}

#[test]
fn logout_retires_every_owner_and_fences_settling_work() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    h.replace(view, vec![inline("$r1", 1), inline("$r2", 2)])
        .unwrap();
    let starts = started(&h.ledger.take_effects());
    h.ledger.complete_task(starts[0].0, published(10, 1));
    h.ledger
        .request_interim(
            SourceVersion::new("$avatar", 1),
            DisplayPurpose::Avatar,
            &MediaFacts::default(),
        )
        .unwrap();
    h.ledger.logout();
    let counts = h.counts();
    assert_eq!(
        (
            counts.views,
            counts.live_grants,
            counts.interim_consumers,
            counts.handles,
            counts.works
        ),
        (0, 0, 0, 0, 0)
    );
    assert_eq!(
        counts.cache_entries, 0,
        "logout takes precedence over reuse"
    );
    // Settling work is dropped.
    assert!(!h.ledger.complete_task(starts[1].0, published(10, 2)));
    h.settle();
    assert_eq!(h.counts(), DemandCounts::default());
    assert_eq!(
        h.ledger.open_view(scope(1, 0, "!a:example.invalid"), T0),
        Err(DemandError::SessionRetired)
    );
}

// ----- handoff -------------------------------------------------------------

fn handle_of(outcome: OpenOutcome) -> (koushi_core::display_demand::HandleId, bool) {
    match outcome {
        OpenOutcome::Handle {
            handle,
            preview_pinned,
        } => (handle, preview_pinned),
        other => panic!("expected a handle, got {other:?}"),
    }
}

#[test]
fn open_from_a_visible_row_then_scroll_out_keeps_the_viewer_access() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let slot = quote("$reply-2", 3, "$image");
    h.replace(view, vec![slot.clone()]).unwrap();
    h.settle();
    let (handle, pinned) = handle_of(h.ledger.open_from_row(
        view,
        &slot.slot,
        slot.attachment,
        &slot.source,
        &h.projection,
    ));
    assert!(
        pinned,
        "the handle pins the displayed preview in the same step"
    );
    // The replacement omitting the slot comes after the open on the channel.
    h.replace(view, vec![]).unwrap();
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::WithdrawReady { work: work(&slot) }));
    assert_eq!(h.counts().live_grants, 0, "the row holds no grant");
    assert!(
        h.ledger.handle_preview_digest(handle).is_some(),
        "the viewer keeps access"
    );
    assert_eq!(
        h.evict_count(),
        0,
        "eviction never reclaims a handle-pinned entry"
    );

    // Close before the original arrives: the late acquisition is released.
    assert!(h.ledger.close_handle(handle));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::CancelOriginal { handle }]
    );
    assert!(!h.ledger.original_settled(handle, &slot.source));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseLateAcquisition { handle }]
    );
    assert_eq!(h.counts().handles, 0);
}

impl Harness {
    fn evict_count(&mut self) -> usize {
        let reclaimed = self.ledger.evict_unpinned();
        self.ledger.take_effects();
        reclaimed.len()
    }
}

#[test]
fn exit_wins_when_the_replacement_is_processed_before_the_open() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let slot = inline("$r1", 1);
    h.replace(view, vec![slot.clone()]).unwrap();
    h.settle();
    h.replace(view, vec![]).unwrap();
    let (handle, pinned) = handle_of(h.ledger.open_from_row(
        view,
        &slot.slot,
        slot.attachment,
        &slot.source,
        &h.projection,
    ));
    assert!(!pinned, "exit won: no preview pin, independent acquisition");
    assert!(
        h.ledger
            .take_effects()
            .contains(&DemandEffect::StartOriginal {
                handle,
                source: slot.source.clone()
            })
    );
    assert!(h.ledger.original_settled(handle, &slot.source));
    assert!(h.ledger.handle_acquired(handle));
}

#[test]
fn an_open_reports_unavailable_without_creating_a_handle() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let slot = inline("$r1", 1);
    h.replace(view, vec![slot.clone()]).unwrap();
    h.replace(view, vec![]).unwrap();
    h.projection.redacted.insert(slot.source.event_id.clone());
    assert_eq!(
        h.ledger.open_from_row(
            view,
            &slot.slot,
            slot.attachment,
            &slot.source,
            &h.projection
        ),
        OpenOutcome::Unavailable(SourceValidity::Redacted)
    );
    assert_eq!(h.counts().handles, 0);
}

#[test]
fn a_save_accepted_from_the_viewer_survives_the_viewer_close() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let slot = inline("$r1", 1);
    h.replace(view, vec![slot.clone()]).unwrap();
    h.settle();
    let (viewer, _) = handle_of(h.ledger.open_from_row(
        view,
        &slot.slot,
        slot.attachment,
        &slot.source,
        &h.projection,
    ));
    let save = h.ledger.accept_save(viewer).expect("viewer is open");
    assert!(h.ledger.close_handle(viewer));
    assert!(!h.ledger.close_handle(viewer));
    assert!(h.ledger.close_view(view), "the row and view go too");
    assert_eq!(h.ledger.handle_kind(save), Some(HandleKind::Save));
    assert!(h.ledger.handle_preview_digest(save).is_some());
    assert!(
        h.ledger.original_settled(save, &slot.source),
        "the save completes"
    );
    assert!(h.ledger.close_handle(save));
    assert_eq!(h.counts().handles, 0);
}

// ----- sources, redaction, eviction ---------------------------------------

#[test]
fn source_replacement_while_visible_withdraws_ready_and_needs_a_new_revision() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let v1 = inline("$r1", 1);
    h.replace(view, vec![v1.clone()]).unwrap();
    h.settle();
    h.projection.current.push((v1.source.event_id.clone(), 2));
    h.ledger
        .invalidate_source(&v1.source.event_id, Invalidation::Edited);
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::WithdrawReady { work: work(&v1) }));
    assert!(effects.contains(&DemandEffect::ReclaimEntry { work: work(&v1) }));
    assert!(!h.ledger.is_ready(&work(&v1)), "no stale ready ref");

    // The renderer sends the new source under a fresh attachment ID.
    let v2 = DemandEntry {
        attachment: AttachmentId(2),
        source: SourceVersion::new(v1.source.event_id.clone(), 2),
        ..v1.clone()
    };
    h.replace(view, vec![v2.clone()]).unwrap();
    assert_eq!(started(&h.ledger.take_effects()).len(), 1);
    // A set still naming the old revision is refused by validation.
    let ack = h
        .ledger
        .replace_demand(view, 1, 1, 100, vec![v1.clone()], &h.projection, T0)
        .unwrap();
    assert_eq!(
        ack.refused,
        vec![(
            v1.slot.clone(),
            EntryRefusal::Invalid(SourceValidity::Replaced)
        )]
    );
}

#[test]
fn source_replacement_while_hidden_reclaims_the_unpinned_entry() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let v1 = inline("$r1", 1);
    h.replace(view, vec![v1.clone()]).unwrap();
    h.settle();
    h.replace(view, vec![]).unwrap();
    h.ledger.take_effects();
    assert!(h.ledger.cache_digest(&work(&v1)).is_some());
    h.ledger
        .invalidate_source(&v1.source.event_id, Invalidation::Edited);
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReclaimEntry { work: work(&v1) }]
    );
    assert_eq!(h.ledger.cache_digest(&work(&v1)), None);
}

#[test]
fn redaction_revokes_grants_and_drops_the_running_writer() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let first = quote("$reply-1", 1, "$image");
    let second = quote("$reply-2", 2, "$image");
    h.replace(
        view,
        vec![first.clone(), second.clone(), inline("$other", 3)],
    )
    .unwrap();
    let starts = started(&h.ledger.take_effects());
    h.ledger.invalidate_source("$image", Invalidation::Redacted);
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::GrantRevoked {
        view,
        slot: first.slot.clone()
    }));
    assert!(effects.contains(&DemandEffect::GrantRevoked {
        view,
        slot: second.slot.clone()
    }));
    assert!(cancelled(&effects).contains(&starts[0].0));
    assert!(!h.ledger.complete_task(starts[0].0, published(10, 1)));
    assert_eq!(h.ledger.cache_digest(&work(&first)), None);
    assert_eq!(
        h.ledger.granted(view).len(),
        1,
        "unrelated slots keep their grant"
    );
}

#[test]
fn a_fresh_demand_after_eviction_misses_and_refetches() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let slot = inline("$r1", 1);
    h.replace(view, vec![slot.clone()]).unwrap();
    h.settle();
    h.replace(view, vec![]).unwrap();
    h.ledger.take_effects();
    // Re-entry before eviction: a validated cache hit.
    h.replace(view, vec![inline("$r1", 2)]).unwrap();
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::ReadyPublished {
        work: work(&slot),
        from_cache: true
    }));
    assert_eq!(h.evict_count(), 0, "a live grant pins the entry");
    h.replace(view, vec![]).unwrap();
    h.ledger.take_effects();
    assert_eq!(h.evict_count(), 1);
    h.replace(view, vec![inline("$r1", 3)]).unwrap();
    assert_eq!(
        started(&h.ledger.take_effects()).len(),
        1,
        "a miss starts a task"
    );
}

#[test]
fn a_paused_writer_resumed_after_an_edit_discards_only_its_own_staging() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let event = "$photo";
    let preview_v1 = entry("$row", 1, event, DisplayPurpose::InlineMedia);
    let thumb_v1 = DemandEntry {
        slot: SlotKey::new("$reply", "quote"),
        ..entry("$reply", 2, event, DisplayPurpose::QuoteThumbnail)
    };
    h.replace(view, vec![preview_v1.clone(), thumb_v1.clone()])
        .unwrap();
    let starts = started(&h.ledger.take_effects());
    let (preview_job, paused_writer) = (starts[0].0, starts[1].0);
    const BYTES_V1: u64 = 0xA1;
    const BYTES_V2: u64 = 0xB2;
    h.ledger
        .complete_task(preview_job, published(100, BYTES_V1));
    // An authorized save reads the v1 bytes.
    let (viewer, _) = handle_of(h.ledger.open_from_row(
        view,
        &preview_v1.slot,
        preview_v1.attachment,
        &preview_v1.source,
        &h.projection,
    ));
    let save = h.ledger.accept_save(viewer).unwrap();
    h.ledger.close_handle(viewer);

    // Edit: v1 is retired; the paused thumbnail writer keeps running.
    h.projection.current.push((event.to_owned(), 2));
    h.ledger.invalidate_source(event, Invalidation::Edited);
    h.ledger.take_effects();
    let preview_v2 = DemandEntry {
        attachment: AttachmentId(3),
        source: SourceVersion::new(event, 2),
        ..preview_v1.clone()
    };
    h.replace(view, vec![preview_v2.clone()]).unwrap();
    let v2_job = started(&h.ledger.take_effects())[0].0;
    h.ledger.complete_task(v2_job, published(100, BYTES_V2));
    h.ledger.take_effects();

    // Resume the old writer.
    assert!(!h.ledger.complete_task(paused_writer, published(50, 0xDEAD)));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::DiscardStaging { job: paused_writer }],
        "the stale writer discards only its own staging"
    );
    // Eviction under pressure keeps the authorized reader's entry.
    h.evict_count();
    assert_eq!(h.ledger.handle_preview_digest(save), Some(BYTES_V1));
    assert_eq!(h.ledger.cache_digest(&work(&preview_v2)), Some(BYTES_V2));
    assert_eq!(
        h.ledger.cache_digest(&work(&preview_v1)),
        None,
        "new readers miss v1"
    );
    assert_eq!(h.ledger.cache_digest(&work(&thumb_v1)), None);
    // The retired entry is reclaimed after its last hold.
    h.ledger.close_handle(save);
    assert_eq!(
        h.ledger.take_effects(),
        vec![
            DemandEffect::CancelOriginal { handle: save },
            DemandEffect::ReclaimEntry {
                work: work(&preview_v1)
            }
        ]
    );
}

// ----- scroll independence -------------------------------------------------

fn scroll_through(rows: usize) -> DemandCounts {
    const VISIBLE: usize = 10;
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let mut attachment = 0_u64;
    let mut window = |h: &mut Harness, top: usize| {
        let set: Vec<DemandEntry> = (top..top + VISIBLE)
            .map(|row| {
                attachment += 1;
                inline(&format!("$r{row}"), attachment)
            })
            .collect();
        h.replace(view, set).unwrap();
        h.settle();
    };
    for top in (0..rows - VISIBLE).step_by(VISIBLE / 2) {
        window(&mut h, top);
    }
    window(&mut h, 0);
    h.evict_count();
    h.counts()
}

#[test]
fn live_counts_after_returning_are_independent_of_the_distance_scrolled() {
    let expected = DemandCounts {
        views: 1,
        live_grants: 10,
        works: 10,
        ready_works: 10,
        pinned_bytes: 10 * 1024,
        cache_entries: 10,
        ..DemandCounts::default()
    };
    for rows in [100, 1_000, 10_000] {
        assert_eq!(
            scroll_through(rows),
            expected,
            "after scrolling {rows} rows"
        );
    }
}

// ----- audit of 14d554ce: findings 1 to 5 and 8 ------------------------------

fn admitted(effects: &[DemandEffect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            DemandEffect::StartTask { work, .. } => Some(work.source.event_id.clone()),
            DemandEffect::ReadyPublished {
                work,
                from_cache: true,
            } => Some(format!("hit:{}", work.source.event_id)),
            _ => None,
        })
        .collect()
}

/// Finding 1: the size check precedes per-entry checks, so a newer oversized
/// set that also names a slot twice installs the empty set at its revision.
#[test]
fn a_newer_oversized_set_with_a_duplicate_slot_still_installs_the_empty_set() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let held = inline("$held", 1);
    h.replace_at(view, 1, vec![held.clone()]).unwrap();
    h.settle();
    assert_eq!(h.counts().pinned_bytes, 1024);

    let mut oversized: Vec<DemandEntry> = (0..TIMELINE_DEMAND_SET_ENTRIES_MAX)
        .map(|row| inline(&format!("$o{row}"), 10 + row as u64))
        .collect();
    oversized.push(oversized[0].clone());
    assert_eq!(oversized.len(), TIMELINE_DEMAND_SET_ENTRIES_MAX + 1);
    assert_eq!(
        h.replace_at(view, 2, oversized.clone()),
        Err(DemandError::DemandSetTooLarge)
    );
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::WithdrawReady { work: work(&held) }));
    let counts = h.counts();
    assert_eq!(
        (counts.live_grants, counts.works, counts.pinned_bytes),
        (0, 0, 0)
    );
    // Revision 2 is installed: an older revision is stale, an identical replay
    // repeats the rejection, and any other payload for revision 2 conflicts.
    assert_eq!(
        h.replace_at(view, 1, vec![held.clone()]),
        Err(DemandError::StaleRevision)
    );
    assert_eq!(
        h.replace_at(view, 2, oversized),
        Err(DemandError::DemandSetTooLarge)
    );
    assert_eq!(
        h.replace_at(view, 2, vec![held]),
        Err(DemandError::ConflictingRevision)
    );
    assert_eq!(h.counts().live_grants, 0);
}

/// Finding 2: an unchanged entry (same slot, attachment and source) is
/// validated again with every set; it keeps its grant only while valid.
#[test]
fn an_unchanged_entry_that_no_longer_validates_loses_its_grant() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let ready = inline("$ready", 1);
    let running = inline("$running", 2);
    h.replace(view, vec![ready.clone()]).unwrap();
    h.settle();
    h.replace(view, vec![ready.clone(), running.clone()])
        .unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    assert_eq!(h.ledger.granted(view).len(), 2);

    // Redaction and loss of authorization reach the projection only; the
    // renderer repeats the very same entries.
    h.projection.redacted.insert(ready.source.event_id.clone());
    h.projection
        .redacted
        .insert(running.source.event_id.clone());
    h.revision += 1;
    let ack = h
        .ledger
        .replace_demand(
            view,
            1,
            1,
            h.revision,
            vec![ready.clone(), running.clone()],
            &h.projection,
            T0,
        )
        .unwrap();
    assert_eq!(
        ack.refused,
        vec![
            (
                ready.slot.clone(),
                EntryRefusal::Invalid(SourceValidity::Redacted)
            ),
            (
                running.slot.clone(),
                EntryRefusal::Invalid(SourceValidity::Redacted)
            ),
        ]
    );
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::WithdrawReady { work: work(&ready) }));
    assert_eq!(cancelled(&effects), vec![job]);
    assert!(h.ledger.granted(view).is_empty());
    assert_eq!(h.counts().live_grants, 0);
    // The running writer is fenced.
    assert!(!h.ledger.complete_task(job, published(10, 9)));
}

/// Builds pinned ready entries of the given sizes in `view` (one entry per
/// size, in order) and returns them.
fn fill_ready(h: &mut Harness, view: ViewId, prefix: &str, sizes: &[u64]) -> Vec<DemandEntry> {
    let set: Vec<DemandEntry> = sizes
        .iter()
        .enumerate()
        .map(|(row, _)| inline(&format!("${prefix}{row}"), 5_000 + row as u64))
        .collect();
    h.replace(view, set.clone()).unwrap();
    loop {
        let starts = started(&h.ledger.take_effects());
        if starts.is_empty() {
            break;
        }
        for (job, work) in starts {
            let row = set
                .iter()
                .position(|entry| entry.source == work.source)
                .unwrap();
            h.ledger.complete_task(job, published(sizes[row], job.0));
        }
    }
    assert_eq!(h.counts().ready_works, sizes.len());
    set
}

/// Finding 3: a deferred cache hit holds no pin and is looked up when its
/// turn comes; if the entry was evicted while deferred it is a miss and
/// starts a task, never a `Ready` without bytes.
#[test]
fn a_cache_hit_evicted_while_deferred_becomes_a_miss_and_starts_a_task() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    // An unpinned cache entry for X.
    let x = inline("$x", 1);
    h.replace(view, vec![x.clone()]).unwrap();
    h.settle();
    h.replace(view, vec![]).unwrap();
    h.ledger.take_effects();
    assert!(h.ledger.cache_digest(&work(&x)).is_some());

    // Pin every byte, then demand X behind the full set.
    let fit = (DISPLAY_PINNED_BYTES_MAX / DISPLAY_PREVIEW_ENTRY_MAX_BYTES) as usize;
    let mut set = fill_ready(
        &mut h,
        view,
        "p",
        &vec![DISPLAY_PREVIEW_ENTRY_MAX_BYTES; fit],
    );
    assert_eq!(h.counts().pinned_bytes, DISPLAY_PINNED_BYTES_MAX);
    set.push(DemandEntry {
        attachment: AttachmentId(2),
        ..x.clone()
    });
    h.replace(view, set.clone()).unwrap();
    assert!(h.ledger.take_effects().is_empty());
    assert!(h.ledger.is_deferred(&work(&x)));

    // Eviction under pressure reclaims X's unpinned entry while X waits.
    let reclaimed = h.ledger.evict_unpinned();
    assert_eq!(reclaimed, vec![work(&x)]);
    h.ledger.take_effects();

    // Headroom returns: X misses and starts a task.
    set.remove(0);
    h.replace(view, set).unwrap();
    let effects = h.ledger.take_effects();
    assert_eq!(admitted(&effects), vec![x.source.event_id.clone()]);
    assert!(!h.ledger.is_ready(&work(&x)));
}

/// Finding 4: every admission path follows one strict account-wide order:
/// the latest revision's entry order, a cache hit only in its turn, interim
/// consumers first in, first out, and a supersession or close resumes it.
#[test]
fn cached_reordered_and_interim_demand_follow_one_strict_account_wide_order() {
    let mut h = Harness::new();
    let older = h.open(1, 0, "!a:example.invalid");
    let newer = h.open(1, 1, "!b:example.invalid");
    // An unpinned cache entry for w1.
    let w1 = inline("$w1", 1);
    h.replace(newer, vec![w1.clone()]).unwrap();
    h.settle();
    h.replace(newer, vec![]).unwrap();
    h.ledger.take_effects();

    // Six interim fillers take every active place.
    for n in 0..6 {
        h.ledger
            .request_interim(
                SourceVersion::new(format!("$f{n}"), 1),
                DisplayPurpose::Avatar,
                &MediaFacts::default(),
            )
            .unwrap();
    }
    let fillers = started(&h.ledger.take_effects());
    assert_eq!(fillers.len(), 6);

    let (v1, v2) = (inline("$v1", 10), inline("$v2", 11));
    // The hit sits behind w2 in its own view's order.
    h.replace(
        newer,
        vec![
            inline("$w2", 12),
            DemandEntry {
                attachment: AttachmentId(2),
                ..w1.clone()
            },
        ],
    )
    .unwrap();
    let i1 = h
        .ledger
        .request_interim(
            SourceVersion::new("$i1", 1),
            DisplayPurpose::Avatar,
            &MediaFacts::default(),
        )
        .unwrap();
    h.ledger
        .request_interim(
            SourceVersion::new("$i2", 1),
            DisplayPurpose::Avatar,
            &MediaFacts::default(),
        )
        .unwrap();
    h.replace(older, vec![v1.clone(), v2.clone()]).unwrap();
    // The older view reorders: it is now the latest accepted revision.
    h.replace(older, vec![v2.clone(), v1.clone()]).unwrap();
    assert!(
        h.ledger.take_effects().is_empty(),
        "the cached w1 waits for its turn behind w2, which has no place"
    );
    assert!(h.ledger.is_deferred(&work(&w1)));

    let mut order = Vec::new();
    for (job, _) in &fillers[..5] {
        h.ledger.complete_task(*job, published(10, 0));
        order.push(admitted(&h.ledger.take_effects()));
    }
    assert_eq!(
        order,
        vec![
            vec!["$media-$v2".to_owned()],
            vec!["$media-$w2".to_owned()],
            vec!["$i1".to_owned()],
            vec!["$media-$v1".to_owned(), "hit:$media-$w1".to_owned()],
            vec!["$i2".to_owned()],
        ]
    );
    assert!(h.ledger.release_interim(i1));
}

#[test]
fn a_close_resumes_the_order_for_other_views() {
    let mut h = Harness::new();
    let busy = h.open(1, 0, "!a:example.invalid");
    let waiting = h.open(1, 1, "!b:example.invalid");
    h.replace(
        busy,
        (0..6)
            .map(|row| inline(&format!("$busy{row}"), row))
            .collect(),
    )
    .unwrap();
    h.ledger.take_effects();
    // Six retiring tasks plus six active: no place is left for the waiter.
    h.replace(busy, vec![]).unwrap();
    h.replace(
        busy,
        (0..6)
            .map(|row| inline(&format!("$next{row}"), 10 + row))
            .collect(),
    )
    .unwrap();
    h.ledger.take_effects();
    h.replace(waiting, vec![inline("$wait", 99)]).unwrap();
    assert!(h.ledger.take_effects().is_empty());
    // Closing the busy view retires its six active tasks; the unsettled cap
    // (16) still has four places, so the waiter starts in the same step.
    assert!(h.ledger.close_view(busy));
    assert_eq!(admitted(&h.ledger.take_effects()), vec!["$media-$wait"]);
}

/// Finding 5: a handle owns exactly the original it was authorized for and
/// tells the executor to release or cancel it on close and on logout.
#[test]
fn a_handle_keeps_only_its_authorized_version_and_releases_it_on_close_and_logout() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let slot = inline("$r1", 1);
    h.replace(view, vec![slot.clone()]).unwrap();
    h.settle();
    let (viewer, _) = handle_of(h.ledger.open_from_row(
        view,
        &slot.slot,
        slot.attachment,
        &slot.source,
        &h.projection,
    ));
    // An open for another view's scope (or a stale attachment) takes no
    // preview pin from this view's grant.
    let other = h.open(1, 1, "!b:example.invalid");
    let (_, pinned) = handle_of(h.ledger.open_from_row(
        other,
        &slot.slot,
        slot.attachment,
        &slot.source,
        &h.projection,
    ));
    assert!(!pinned, "another view's grant is not this open's scope");
    h.ledger.take_effects();

    // An acquisition of another version is released on arrival.
    let edited = SourceVersion::new(slot.source.event_id.clone(), 2);
    assert!(!h.ledger.original_settled(viewer, &edited));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseLateAcquisition { handle: viewer }]
    );
    assert!(!h.ledger.handle_acquired(viewer));
    assert!(h.ledger.original_settled(viewer, &slot.source));
    // A duplicate arrival is not a second hold.
    assert!(!h.ledger.original_settled(viewer, &slot.source));
    h.ledger.take_effects();

    // An independent save keeps its own hold when the viewer closes.
    let save = h.ledger.accept_save(viewer).unwrap();
    h.ledger.take_effects();
    assert!(h.ledger.original_settled(save, &slot.source));
    assert!(h.ledger.close_handle(viewer));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseOriginal { handle: viewer }]
    );
    assert!(h.ledger.handle_acquired(save));

    // Logout releases every acquired original and cancels pending ones.
    let pending = handle_of(h.ledger.open_explicit(
        HandleKind::Viewer,
        &slot.source,
        &h.projection,
    ))
    .0;
    h.ledger.take_effects();
    h.ledger.logout();
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::ReleaseOriginal { handle: save }));
    assert!(effects.contains(&DemandEffect::CancelOriginal { handle: pending }));
    assert_eq!(h.counts().handles, 0);
}

/// Finding 8 (tasks): six active plus ten retiring; all six retire across an
/// exit and a close in one step; places return one settlement at a time in
/// the account-wide order.
#[test]
fn six_active_and_ten_retiring_then_exit_and_close_return_places_in_order() {
    let mut h = Harness::new();
    let a = h.open(1, 0, "!a:example.invalid");
    let b = h.open(1, 1, "!b:example.invalid");
    let c = h.open(1, 2, "!c:example.invalid");
    let rows = |prefix: &str, n: u64, base: u64| -> Vec<DemandEntry> {
        (0..n)
            .map(|row| inline(&format!("${prefix}{row}"), base + row))
            .collect()
    };
    // Ten retiring: six, then four more.
    h.replace(a, rows("a", 6, 0)).unwrap();
    h.replace(a, vec![]).unwrap();
    h.replace(a, rows("b", 4, 100)).unwrap();
    h.replace(a, vec![]).unwrap();
    h.ledger.take_effects();
    assert_eq!(
        (h.counts().active_tasks, h.counts().retiring_tasks),
        (0, 10)
    );
    // Six active: three for A, three for B; one of A's is non-cancellable.
    h.replace(a, rows("x", 3, 200)).unwrap();
    h.replace(b, rows("y", 3, 300)).unwrap();
    let active = started(&h.ledger.take_effects());
    assert_eq!(active.len(), 6);
    h.ledger.set_job_cancellable(active[0].0, false);
    // C waits for places.
    h.replace(c, rows("z", 7, 400)).unwrap();
    assert!(h.ledger.take_effects().is_empty());
    assert_eq!(
        (h.counts().active_tasks, h.counts().retiring_tasks),
        (6, DISPLAY_TASKS_UNSETTLED_MAX - 6)
    );

    // One step: A's slots exit and B closes.
    h.replace(a, vec![]).unwrap();
    assert!(h.ledger.close_view(b));
    let effects = h.ledger.take_effects();
    let expected: Vec<JobId> = active[1..].iter().map(|(job, _)| *job).collect();
    assert_eq!(cancelled(&effects), expected, "A's exits, then B's close");
    assert!(
        started(&effects).is_empty(),
        "every unsettled place is held"
    );
    assert_eq!(h.counts().live_grants, 7);
    assert_eq!(
        (h.counts().active_tasks, h.counts().retiring_tasks),
        (0, DISPLAY_TASKS_UNSETTLED_MAX)
    );

    // Each settlement returns one place; C's entries start in entry order
    // until six are active, then the active cap holds the seventh.
    let mut retiring: Vec<JobId> = (0..10).map(JobId).collect();
    retiring.extend(active.iter().map(|(job, _)| *job));
    let mut order = Vec::new();
    for job in retiring.iter().take(7) {
        h.ledger.complete_task(*job, TaskOutcome::Cancelled);
        order.push(admitted(&h.ledger.take_effects()));
    }
    let expected: Vec<Vec<String>> = (0..6)
        .map(|row| vec![format!("$media-$z{row}")])
        .chain(std::iter::once(Vec::new()))
        .collect();
    assert_eq!(order, expected);
    assert_eq!(h.counts().active_tasks, DISPLAY_TASKS_ACTIVE_MAX);
}

/// Finding 8 (bytes): an uncached waiter with idle task places waits at the
/// byte cap, starts when exactly one reservation of headroom frees, and its
/// reservation survives cancellation until it settles.
#[test]
fn an_uncached_waiter_with_idle_places_waits_for_a_full_reservation_of_headroom() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let per_entry = DISPLAY_PREVIEW_ENTRY_MAX_BYTES;
    let full = (DISPLAY_PINNED_BYTES_MAX / per_entry) as usize;
    // Pinned: (full - 1) entries of 4 MiB plus one byte, i.e. one byte short
    // of a reservation of headroom.
    let mut sizes = vec![per_entry; full - 1];
    sizes.push(1);
    let mut set = fill_ready(&mut h, view, "p", &sizes);
    assert_eq!(
        h.counts().pinned_bytes,
        DISPLAY_PINNED_BYTES_MAX - per_entry + 1
    );

    let waiter = inline("$waiter", 1);
    set.push(waiter.clone());
    h.replace(view, set.clone()).unwrap();
    assert!(h.ledger.take_effects().is_empty());
    assert!(h.ledger.is_deferred(&work(&waiter)));
    assert_eq!(h.counts().active_tasks, 0, "task places are idle");

    // The one-byte entry leaves: exactly one reservation of headroom.
    let one_byte = set.remove(full - 1);
    h.replace(view, set.clone()).unwrap();
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::WithdrawReady {
        work: work(&one_byte)
    }));
    let starts = started(&effects);
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].1, work(&waiter));
    assert_eq!(h.counts().pinned_bytes, DISPLAY_PINNED_BYTES_MAX);

    // The waiter's slot exits: cancelled, but its reservation holds until it
    // settles, so the next uncached waiter still waits.
    set.pop();
    let next = inline("$next", 2);
    set.push(next.clone());
    h.replace(view, set).unwrap();
    let effects = h.ledger.take_effects();
    assert_eq!(cancelled(&effects), vec![starts[0].0]);
    assert!(started(&effects).is_empty());
    assert_eq!(h.counts().retiring_tasks, 1);
    assert_eq!(h.counts().pinned_bytes, DISPLAY_PINNED_BYTES_MAX);
    assert!(h.ledger.is_deferred(&work(&next)));
    h.ledger.complete_task(starts[0].0, TaskOutcome::Cancelled);
    assert_eq!(
        admitted(&h.ledger.take_effects()),
        vec![next.source.event_id.clone()]
    );
}

// ----- audit round 2 --------------------------------------------------------

/// The shared-head case: views A=[X,Y] (newest), B=[X,Z], interim [I].
/// Returns the admission order with all six places free at once, or one
/// place at a time.
fn shared_head_order(all_at_once: bool) -> Vec<String> {
    let mut h = Harness::new();
    let busy = h.open(1, 9, "!busy:example.invalid");
    let mut fillers = Vec::new();
    if all_at_once {
        h.replace(
            busy,
            (0..6)
                .map(|row| inline(&format!("$busy{row}"), 100 + row))
                .collect(),
        )
        .unwrap();
    } else {
        for n in 0..6 {
            h.ledger
                .request_interim(
                    SourceVersion::new(format!("$fill{n}"), 1),
                    DisplayPurpose::Avatar,
                    &MediaFacts::default(),
                )
                .unwrap();
        }
    }
    fillers.extend(started(&h.ledger.take_effects()));
    assert_eq!(fillers.len(), 6);

    let a = h.open(1, 0, "!a:example.invalid");
    let b = h.open(1, 1, "!b:example.invalid");
    h.ledger
        .request_interim(
            SourceVersion::new("$i", 1),
            DisplayPurpose::InlineMedia,
            &MediaFacts::default(),
        )
        .unwrap();
    let x = |row: &str, attachment| entry(row, attachment, "$x", DisplayPurpose::InlineMedia);
    h.replace(b, vec![x("$b-x", 1), inline("$z", 2)]).unwrap();
    h.replace(a, vec![x("$a-x", 3), inline("$y", 4)]).unwrap();
    assert!(h.ledger.take_effects().is_empty());

    let mut order = Vec::new();
    if all_at_once {
        // Closing the busy view retires all six tasks in one step.
        assert!(h.ledger.close_view(busy));
        order.extend(admitted(&h.ledger.take_effects()));
    } else {
        for (job, _) in &fillers[..4] {
            h.ledger.complete_task(*job, published(10, 0));
            order.extend(admitted(&h.ledger.take_effects()));
        }
    }
    order
}

/// Audit round 2, finding 1: work shared with an earlier queue never costs a
/// queue its turn, and the order does not depend on how many places free at
/// once.
#[test]
fn shared_heads_give_the_same_order_whether_places_free_together_or_one_by_one() {
    let expected = vec!["$x", "$media-$z", "$i", "$media-$y"];
    assert_eq!(shared_head_order(true), expected);
    assert_eq!(shared_head_order(false), expected);
}

/// Six interim fillers occupy every place; returns their jobs.
fn occupy_every_place(h: &mut Harness) -> Vec<JobId> {
    for n in 0..6 {
        h.ledger
            .request_interim(
                SourceVersion::new(format!("$fill{n}"), 1),
                DisplayPurpose::Avatar,
                &MediaFacts::default(),
            )
            .unwrap();
    }
    let jobs: Vec<JobId> = started(&h.ledger.take_effects())
        .into_iter()
        .map(|(job, _)| job)
        .collect();
    assert_eq!(jobs.len(), 6);
    jobs
}

/// Audit round 2, finding 1: a view that already had its turn and then
/// moves to the front (a new revision) does not take a second turn before
/// the views still waiting in the pass.
#[test]
fn a_reorder_after_a_view_had_its_turn_does_not_give_it_a_second_turn() {
    let mut h = Harness::new();
    let fillers = occupy_every_place(&mut h);
    let va = h.open(1, 0, "!a:example.invalid");
    let vb = h.open(1, 1, "!b:example.invalid");
    let vc = h.open(1, 2, "!c:example.invalid");
    let (a1, a2) = (inline("$a1", 1), inline("$a2", 2));
    let (b1, b2) = (inline("$b1", 3), inline("$b2", 4));
    let (c1, c2) = (inline("$c1", 5), inline("$c2", 6));
    h.replace(va, vec![a1, a2]).unwrap();
    h.replace(vb, vec![b1.clone(), b2.clone()]).unwrap();
    h.replace(vc, vec![c1, c2]).unwrap();

    let mut order = Vec::new();
    let mut free = fillers.into_iter();
    let mut free_one = |h: &mut Harness, order: &mut Vec<String>| {
        h.ledger
            .complete_task(free.next().unwrap(), published(10, 0));
        order.extend(admitted(&h.ledger.take_effects()));
    };
    free_one(&mut h, &mut order); // vc (newest)
    free_one(&mut h, &mut order); // vb
    // vb, which already had its turn in this pass, reorders its set and
    // moves to the front, ahead of vc and of va, which still waits.
    h.replace(vb, vec![b2, b1]).unwrap();
    assert!(h.ledger.take_effects().is_empty());
    for _ in 0..4 {
        free_one(&mut h, &mut order);
    }
    assert_eq!(
        order,
        vec![
            "$media-$c1",
            "$media-$b1",
            "$media-$a1",
            "$media-$b2",
            "$media-$c2",
            "$media-$a2",
        ],
        "va keeps its turn in the ongoing pass; the next pass follows the new order"
    );
}

/// Audit round 2, finding 1: a view that has not had its turn and moves
/// ahead of the view served last keeps its turn in the ongoing pass, in the
/// new order.
#[test]
fn a_view_moving_ahead_of_the_last_served_keeps_its_turn_in_the_pass() {
    let mut h = Harness::new();
    let fillers = occupy_every_place(&mut h);
    let va = h.open(1, 0, "!a:example.invalid");
    let vb = h.open(1, 1, "!b:example.invalid");
    let vc = h.open(1, 2, "!c:example.invalid");
    let (a1, a2) = (inline("$a1", 1), inline("$a2", 2));
    h.replace(va, vec![a1.clone(), a2.clone()]).unwrap();
    h.replace(vb, vec![inline("$b1", 3), inline("$b2", 4)])
        .unwrap();
    h.replace(vc, vec![inline("$c1", 5), inline("$c2", 6)])
        .unwrap();
    let late = h
        .ledger
        .request_interim(
            SourceVersion::new("$i1", 1),
            DisplayPurpose::Avatar,
            &MediaFacts::default(),
        )
        .unwrap();

    let mut order = Vec::new();
    let mut free = fillers.into_iter();
    let mut free_one = |h: &mut Harness, order: &mut Vec<String>| {
        h.ledger
            .complete_task(free.next().unwrap(), published(10, 0));
        order.extend(admitted(&h.ledger.take_effects()));
    };
    free_one(&mut h, &mut order); // vc (newest)
    // va moves to the front with a new revision; it has not had its turn.
    h.replace(va, vec![a2, a1]).unwrap();
    assert!(h.ledger.take_effects().is_empty());
    for _ in 0..5 {
        free_one(&mut h, &mut order);
    }
    assert_eq!(
        order,
        vec![
            "$media-$c1",
            "$media-$a2",
            "$media-$b1",
            "$i1",
            "$media-$a1",
            "$media-$c2",
        ],
        "the rest of the pass follows the new order, interim last"
    );
    assert!(h.ledger.release_interim(late));
}

/// Audit round 2, finding 2: a version invalidated while a handle pins its
/// retired entry is never admitted again, so the entry is never replaced and
/// the holder keeps its bytes until it releases them.
#[test]
fn an_invalidated_version_held_by_a_handle_is_never_readmitted_or_overwritten() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let slot = inline("$img", 1);
    h.replace(view, vec![slot.clone()]).unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    assert!(h.ledger.complete_task(job, published(100, 0xA11CE)));
    h.ledger.take_effects();
    let (handle, pinned) = handle_of(h.ledger.open_from_row(
        view,
        &slot.slot,
        slot.attachment,
        &slot.source,
        &h.projection,
    ));
    assert!(pinned);
    h.ledger
        .invalidate_source(&slot.source.event_id, Invalidation::Edited);
    h.replace(view, vec![]).unwrap();
    h.ledger.take_effects();
    assert_eq!(h.counts().retired_cache_entries, 1);
    assert_eq!(h.ledger.handle_preview_digest(handle), Some(0xA11CE));

    // An interim path names the invalidated version: settled, no writer.
    let interim = h
        .ledger
        .request_interim(
            slot.source.clone(),
            DisplayPurpose::InlineMedia,
            &MediaFacts::default(),
        )
        .unwrap();
    let effects = h.ledger.take_effects();
    assert!(started(&effects).is_empty(), "{effects:?}");
    assert!(effects.contains(&DemandEffect::WorkSettled {
        work: work(&slot),
        reason: SettledReason::Invalidated,
    }));
    // So does a grant whose validator has not caught up yet.
    h.replace(
        view,
        vec![DemandEntry {
            attachment: AttachmentId(2),
            ..slot.clone()
        }],
    )
    .unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert_eq!(h.ledger.cache_digest(&work(&slot)), None);
    assert_eq!(
        h.ledger.handle_preview_digest(handle),
        Some(0xA11CE),
        "the last holder keeps byte identity"
    );
    assert_eq!(h.evict_count(), 0, "eviction never reclaims the held entry");

    // The last hold goes: the retired entry is reclaimed, never re-admitted.
    assert!(h.ledger.close_handle(handle));
    assert!(
        h.ledger
            .take_effects()
            .contains(&DemandEffect::ReclaimEntry { work: work(&slot) })
    );
    assert!(h.ledger.release_interim(interim));
    let again = h
        .ledger
        .request_interim(
            slot.source.clone(),
            DisplayPurpose::InlineMedia,
            &MediaFacts::default(),
        )
        .unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert_eq!(h.counts().cache_entries, 0);
    assert!(h.ledger.release_interim(again));
}

/// Audit round 2, finding 3: an identical replay reports the installed set.
/// A grant that no longer validates is revoked in the same step before the
/// refusal is reported; an entry refused at installation stays refused even
/// if it validates now.
#[test]
fn an_identical_replay_reports_and_applies_the_installed_outcome() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let ready = inline("$ready", 1);
    let refused = inline("$refused", 2);
    h.projection
        .redacted
        .insert(refused.source.event_id.clone());
    h.replace(view, vec![ready.clone(), refused.clone()])
        .unwrap();
    h.settle();
    assert_eq!(
        h.ledger.granted(view),
        vec![(ready.slot.clone(), ready.attachment)]
    );

    // The projection changes; the renderer replays the same revision.
    h.projection.redacted.clear();
    h.projection.redacted.insert(ready.source.event_id.clone());
    let replay = |h: &mut Harness| {
        h.ledger
            .replace_demand(
                view,
                1,
                1,
                h.revision,
                vec![ready.clone(), refused.clone()],
                &h.projection,
                T0,
            )
            .unwrap()
    };
    let ack = replay(&mut h);
    assert!(ack.replayed);
    let expected = vec![
        (
            ready.slot.clone(),
            EntryRefusal::Invalid(SourceValidity::Redacted),
        ),
        (
            refused.slot.clone(),
            EntryRefusal::Invalid(SourceValidity::Redacted),
        ),
    ];
    assert_eq!(ack.refused, expected);
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::WithdrawReady { work: work(&ready) }));
    assert!(effects.contains(&DemandEffect::GrantRevoked {
        view,
        slot: ready.slot.clone(),
    }));
    assert!(started(&effects).is_empty(), "a replay never grants");
    assert_eq!(h.counts().live_grants, 0);
    // The open no longer takes the live-grant path.
    assert_eq!(
        h.ledger.open_from_row(
            view,
            &ready.slot,
            ready.attachment,
            &ready.source,
            &h.projection
        ),
        OpenOutcome::Unavailable(SourceValidity::Redacted)
    );
    // Replaying again, with the projection valid again, still describes the
    // installed set.
    h.projection.redacted.clear();
    assert_eq!(replay(&mut h).refused, expected);
    assert!(h.ledger.take_effects().is_empty());
    assert_eq!(h.counts().live_grants, 0);
}

/// Audit round 3, finding 1: a version known only to a retiring job is still
/// recorded as invalidated. The last consumer of an uncached preview goes
/// before its job settles, so the work leaves the ledger while the job keeps
/// running; invalidating the source then must still fence that version, so a
/// later interim for it settles `Invalidated` and never starts a new writer.
#[test]
fn a_version_known_only_to_a_retiring_job_is_never_readmitted() {
    let mut h = Harness::new();
    let slot = inline("$img", 1);
    let first = h
        .ledger
        .request_interim(
            slot.source.clone(),
            DisplayPurpose::InlineMedia,
            &MediaFacts::default(),
        )
        .unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    assert!(h.ledger.release_interim(first));
    assert!(
        h.ledger
            .take_effects()
            .contains(&DemandEffect::CancelTask { job })
    );

    h.ledger
        .invalidate_source(&slot.source.event_id, Invalidation::Edited);
    h.ledger.take_effects();

    let again = h
        .ledger
        .request_interim(
            slot.source.clone(),
            DisplayPurpose::InlineMedia,
            &MediaFacts::default(),
        )
        .unwrap();
    let effects = h.ledger.take_effects();
    assert!(started(&effects).is_empty(), "{effects:?}");
    assert!(effects.contains(&DemandEffect::WorkSettled {
        work: work(&slot),
        reason: SettledReason::Invalidated,
    }));
    // The fenced job settles late; nothing is published for the version.
    h.ledger.complete_task(job, published(100, 0xA11CE));
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert_eq!(h.ledger.cache_digest(&work(&slot)), None);
    assert!(h.ledger.release_interim(again));
}

/// Audit round 4, finding 1: an `Edited` invalidation leaves the grant
/// installed until the replacement arrives. A row open in that window must
/// not ride the stale grant: it is validated afresh and refused, so no
/// handle and no original acquisition start for the old version, even while
/// the projection still lags. The replacement then acquires normally.
#[test]
fn a_row_open_between_an_edit_and_its_replacement_never_starts_the_old_original() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let v1 = inline("$img", 1);
    h.replace(view, vec![v1.clone()]).unwrap();
    h.settle();
    h.ledger
        .invalidate_source(&v1.source.event_id, Invalidation::Edited);
    h.ledger.take_effects();
    let handles_before = h.counts().handles;
    let starts_original = |effects: &[DemandEffect], source: &SourceVersion| {
        effects.iter().any(
            |effect| matches!(effect, DemandEffect::StartOriginal { source: s, .. } if s == source),
        )
    };

    // The projection has not caught up yet: still refused.
    assert_eq!(
        h.ledger
            .open_from_row(view, &v1.slot, v1.attachment, &v1.source, &h.projection),
        OpenOutcome::Unavailable(SourceValidity::Replaced)
    );
    assert!(!starts_original(&h.ledger.take_effects(), &v1.source));
    // The projection now names the new revision: refused as Replaced.
    h.projection.current.push((v1.source.event_id.clone(), 2));
    assert_eq!(
        h.ledger
            .open_from_row(view, &v1.slot, v1.attachment, &v1.source, &h.projection),
        OpenOutcome::Unavailable(SourceValidity::Replaced)
    );
    assert!(!starts_original(&h.ledger.take_effects(), &v1.source));
    assert_eq!(h.counts().handles, handles_before, "no new handle");

    // The replacement path still acquires normally.
    let v2 = DemandEntry {
        attachment: AttachmentId(2),
        source: SourceVersion::new(v1.source.event_id.clone(), 2),
        ..v1.clone()
    };
    h.replace(view, vec![v2.clone()]).unwrap();
    h.settle();
    let (handle, pinned) =
        handle_of(
            h.ledger
                .open_from_row(view, &v2.slot, v2.attachment, &v2.source, &h.projection),
        );
    assert!(pinned, "the new revision's preview is ready");
    assert!(starts_original(&h.ledger.take_effects(), &v2.source));
    assert!(h.ledger.original_settled(handle, &v2.source));
    assert!(h.ledger.close_handle(handle));
}

/// #2553 audit round 4, non-row paths: an explicit open (gallery, quote,
/// save) of a version already invalidated is refused as `Replaced` even when
/// the projection still lags and calls it `Valid`. No handle and no
/// `StartOriginal` start for it; a handle opened before the edit keeps
/// reading, and the save it accepts retains a hold on that acquisition
/// (`RetainOriginal`) instead of starting a new one (#2553 audit round 5).
#[test]
fn an_explicit_open_of_an_invalidated_version_never_starts_the_old_original() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let v1 = inline("$img", 1);
    h.replace(view, vec![v1.clone()]).unwrap();
    h.settle();
    let (existing, _) = handle_of(h.ledger.open_explicit(
        HandleKind::Viewer,
        &v1.source,
        &h.projection,
    ));
    assert!(h.ledger.original_settled(existing, &v1.source));
    h.ledger
        .invalidate_source(&v1.source.event_id, Invalidation::Edited);
    h.ledger.take_effects();
    let handles_before = h.counts().handles;
    let starts_original = |effects: &[DemandEffect], source: &SourceVersion| {
        effects.iter().any(
            |effect| matches!(effect, DemandEffect::StartOriginal { source: s, .. } if s == source),
        )
    };

    // The projection has not caught up: it still answers `Valid` for v1.
    for kind in [HandleKind::Viewer, HandleKind::Save] {
        assert_eq!(
            h.ledger.open_explicit(kind, &v1.source, &h.projection),
            OpenOutcome::Unavailable(SourceValidity::Replaced)
        );
        assert!(!starts_original(&h.ledger.take_effects(), &v1.source));
    }
    assert_eq!(h.counts().handles, handles_before, "no new handle");

    // The handle opened before the edit keeps reading, and its save too: the
    // save is retained access to the acquisition `existing` holds, not a new
    // acquisition of the invalidated version.
    assert!(h.ledger.handle_acquired(existing));
    let save = h.ledger.accept_save(existing).expect("handle is open");
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::RetainOriginal {
            handle: save,
            from: existing,
            source: v1.source.clone(),
        }],
        "a hold on the existing acquisition, no StartOriginal"
    );
    assert_eq!(h.counts().handles, handles_before + 1, "only the save");
    assert!(h.ledger.handle_acquired(save));
    // Nothing was started for the save: an arrival for it is released late.
    assert!(!h.ledger.original_settled(save, &v1.source));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseLateAcquisition { handle: save }]
    );
    // Closing the viewer releases only its own hold; the save keeps reading.
    assert!(h.ledger.close_handle(existing));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseOriginal { handle: existing }]
    );
    assert!(h.ledger.handle_acquired(save));
    assert!(h.ledger.close_handle(save));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseOriginal { handle: save }]
    );

    // A pre-edit handle whose original is still pending holds no bytes to
    // retain: its save is refused and nothing starts.
    let v2 = SourceVersion::new(v1.source.event_id.clone(), 2);
    let (pending, _) = handle_of(
        h.ledger
            .open_explicit(HandleKind::Viewer, &v2, &h.projection),
    );
    h.ledger.take_effects();
    h.ledger
        .invalidate_source(&v2.event_id, Invalidation::Edited);
    h.ledger.take_effects();
    assert_eq!(h.ledger.accept_save(pending), None);
    assert!(!starts_original(&h.ledger.take_effects(), &v2));
    assert!(h.ledger.close_handle(pending));
    h.ledger.take_effects();

    // A later open of the replacement still acquires normally, and its save
    // starts its own acquisition.
    let v3 = SourceVersion::new(v1.source.event_id.clone(), 3);
    let (replacement, _) = handle_of(h.ledger.open_explicit(
        HandleKind::Viewer,
        &v3,
        &h.projection,
    ));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::StartOriginal {
            handle: replacement,
            source: v3.clone(),
        }]
    );
    assert!(h.ledger.original_settled(replacement, &v3));
    let fresh_save = h.ledger.accept_save(replacement).expect("handle is open");
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::StartOriginal {
            handle: fresh_save,
            source: v3.clone(),
        }]
    );
    assert!(h.ledger.close_handle(replacement));
    assert!(h.ledger.close_handle(fresh_save));
}

// ----- inline rendition (owner decision point 2) ---------------------------

fn facts(shape: MediaShape) -> MediaFacts {
    MediaFacts {
        shape,
        ..MediaFacts::default()
    }
}

fn encrypted(thumbnail_file_long_edge: Option<u32>) -> MediaFacts {
    MediaFacts {
        encrypted: true,
        thumbnail_file_long_edge,
        ..MediaFacts::default()
    }
}

fn with_size(facts: MediaFacts, declared_size: Option<u64>) -> MediaFacts {
    MediaFacts {
        declared_size,
        ..facts
    }
}

fn keyed(entry: &DemandEntry, rendition: Rendition) -> WorkKey {
    WorkKey {
        source: entry.source.clone(),
        rendition,
    }
}

fn fallbacks(effects: &[DemandEffect]) -> Vec<(WorkKey, WorkKey, SettledReason)> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            DemandEffect::RenditionFallback { from, to, reason } => {
                Some((from.clone(), to.clone(), *reason))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn inline_and_quote_renditions_follow_the_media_facts() {
    let sticker = MediaFacts {
        sticker: true,
        ..MediaFacts::default()
    };
    let cases = [
        // (facts, inline, quote)
        (
            MediaFacts::default(),
            Rendition::InlineThumbnail,
            Rendition::QuoteThumbnail,
        ),
        // PNG and lossless WebP stay original inline; the small quote box
        // takes the thumbnail.
        (
            facts(MediaShape::LosslessStill),
            Rendition::InlineOriginal,
            Rendition::QuoteThumbnail,
        ),
        (
            facts(MediaShape::Animated),
            Rendition::InlineOriginal,
            Rendition::QuoteOriginal,
        ),
        (sticker, Rendition::InlineOriginal, Rendition::QuoteOriginal),
        // Encrypted: `thumbnail_file` when its long edge reaches 800 (inline)
        // or 480 (quote), else the original.
        (
            encrypted(Some(800)),
            Rendition::InlineThumbnail,
            Rendition::QuoteThumbnail,
        ),
        (
            encrypted(Some(799)),
            Rendition::InlineOriginal,
            Rendition::QuoteThumbnail,
        ),
        (
            encrypted(Some(480)),
            Rendition::InlineOriginal,
            Rendition::QuoteThumbnail,
        ),
        (
            encrypted(Some(479)),
            Rendition::InlineOriginal,
            Rendition::QuoteOriginal,
        ),
        (
            encrypted(None),
            Rendition::InlineOriginal,
            Rendition::QuoteOriginal,
        ),
        // An encrypted PNG or lossless WebP is decided by its
        // `thumbnail_file` like any encrypted image: the lossless exception
        // is for the plaintext server thumbnail only.
        (
            MediaFacts {
                shape: MediaShape::LosslessStill,
                ..encrypted(Some(800))
            },
            Rendition::InlineThumbnail,
            Rendition::QuoteThumbnail,
        ),
        (
            MediaFacts {
                shape: MediaShape::LosslessStill,
                ..encrypted(Some(799))
            },
            Rendition::InlineOriginal,
            Rendition::QuoteThumbnail,
        ),
        (
            MediaFacts {
                shape: MediaShape::LosslessStill,
                ..encrypted(None)
            },
            Rendition::InlineOriginal,
            Rendition::QuoteOriginal,
        ),
        // An encrypted animated image or sticker stays original whatever
        // its `thumbnail_file`.
        (
            MediaFacts {
                shape: MediaShape::Animated,
                ..encrypted(Some(1600))
            },
            Rendition::InlineOriginal,
            Rendition::QuoteOriginal,
        ),
        (
            MediaFacts {
                sticker: true,
                ..encrypted(Some(1600))
            },
            Rendition::InlineOriginal,
            Rendition::QuoteOriginal,
        ),
        // Not an image (video poster): never an original-derived rendition.
        (
            facts(MediaShape::Other),
            Rendition::InlineThumbnail,
            Rendition::QuoteThumbnail,
        ),
        (
            MediaFacts {
                encrypted: true,
                ..facts(MediaShape::Other)
            },
            Rendition::InlineThumbnail,
            Rendition::QuoteThumbnail,
        ),
    ];
    for (facts, inline, quote) in cases {
        assert_eq!(
            select_rendition(DisplayPurpose::InlineMedia, &facts),
            inline,
            "{facts:?}"
        );
        assert_eq!(
            select_rendition(DisplayPurpose::QuoteThumbnail, &facts),
            quote,
            "{facts:?}"
        );
    }
    assert_eq!(
        Rendition::InlineThumbnail.original_fallback(),
        Some(Rendition::InlineOriginal)
    );
    assert_eq!(
        Rendition::QuoteThumbnail.original_fallback(),
        Some(Rendition::QuoteOriginal)
    );
    for rendition in [
        Rendition::Thumbnail,
        Rendition::BoundedPreview,
        Rendition::InlineOriginal,
        Rendition::QuoteOriginal,
    ] {
        assert_eq!(rendition.original_fallback(), None);
    }
}

#[test]
fn an_original_inline_reserves_its_declared_size_and_settles_to_the_real_size() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let png = inline("png", 1);
    h.projection.facts.insert(
        png.source.event_id.clone(),
        with_size(facts(MediaShape::LosslessStill), Some(10 * MIB)),
    );
    h.replace(view, vec![png.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    let original = keyed(&png, Rendition::InlineOriginal);
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].1, original);
    assert_eq!(h.counts().pinned_bytes, 10 * MIB);
    // Larger than `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`: not `TooLarge`, the real
    // size replaces the reservation.
    assert!(h.ledger.complete_task(starts[0].0, published(6 * MIB, 7)));
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::ReadyPublished {
        work: original.clone(),
        from_cache: false,
    }));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, DemandEffect::WorkSettled { .. }))
    );
    assert!(h.ledger.is_ready(&original));
    assert_eq!(h.counts().pinned_bytes, 6 * MIB);
    assert_eq!(h.ledger.cache_digest(&original), Some(7));
}

#[test]
fn an_original_of_unknown_size_reserves_4_mib() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let gif = inline("gif", 1);
    h.projection
        .facts
        .insert(gif.source.event_id.clone(), facts(MediaShape::Animated));
    h.replace(view, vec![gif.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts[0].1, keyed(&gif, Rendition::InlineOriginal));
    assert_eq!(h.counts().pinned_bytes, 4 * MIB);
}

#[test]
fn an_original_that_does_not_fit_is_deferred_until_headroom_frees() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let a = inline("a", 1);
    let b = inline("b", 2);
    for (entry, size) in [(&a, 200 * MIB), (&b, 100 * MIB)] {
        h.projection.facts.insert(
            entry.source.event_id.clone(),
            with_size(facts(MediaShape::Animated), Some(size)),
        );
    }
    h.replace(view, vec![a.clone(), b.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 1, "200 + 100 MiB exceeds the 256 MiB cap");
    assert!(h.ledger.is_deferred(&keyed(&b, Rendition::InlineOriginal)));
    assert_eq!(h.counts().pinned_bytes, 200 * MIB);
    // Settled to its real size, `a` leaves room for `b`'s reservation.
    h.ledger.complete_task(starts[0].0, published(150 * MIB, 1));
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].1, keyed(&b, Rendition::InlineOriginal));
    assert_eq!(h.counts().pinned_bytes, 250 * MIB);
}

#[test]
fn a_single_original_larger_than_the_cap_goes_in_only_when_nothing_else_is_pinned() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let small = inline("small", 1);
    let huge = inline("huge", 2);
    h.projection.facts.insert(
        huge.source.event_id.clone(),
        with_size(facts(MediaShape::Animated), Some(300 * MIB)),
    );
    // Behind a pinned thumbnail, the oversized original waits.
    h.replace(view, vec![small.clone(), huge.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].1, work(&small));
    h.ledger.complete_task(starts[0].0, published(MIB, 1));
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert!(
        h.ledger
            .is_deferred(&keyed(&huge, Rendition::InlineOriginal))
    );
    // With nothing else pinned it goes in alone, over the cap.
    h.replace(view, vec![huge.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].1, keyed(&huge, Rendition::InlineOriginal));
    assert_eq!(h.counts().pinned_bytes, 300 * MIB);
    // Nothing else starts while it is pinned.
    let other = inline("other", 3);
    h.replace(view, vec![huge.clone(), other.clone()]).unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert!(h.ledger.is_deferred(&work(&other)));
}

#[test]
fn a_failed_inline_thumbnail_falls_back_to_the_original() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let photo = inline("photo", 1);
    h.projection.facts.insert(
        photo.source.event_id.clone(),
        with_size(MediaFacts::default(), Some(2 * MIB)),
    );
    h.replace(view, vec![photo.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    let thumbnail = keyed(&photo, Rendition::InlineThumbnail);
    let original = keyed(&photo, Rendition::InlineOriginal);
    assert_eq!(starts[0].1, thumbnail);
    assert!(h.ledger.complete_task(starts[0].0, TaskOutcome::Failed));
    let effects = h.ledger.take_effects();
    assert_eq!(
        fallbacks(&effects),
        vec![(thumbnail.clone(), original.clone(), SettledReason::Failed)]
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, DemandEffect::WorkSettled { .. }))
    );
    let starts = started(&effects);
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].1, original);
    assert_eq!(h.counts().pinned_bytes, 2 * MIB, "declared size reserved");
    h.ledger.complete_task(starts[0].0, published(2 * MIB, 3));
    assert!(h.ledger.is_ready(&original));
    // A new revision naming the same slot keeps the grant on the original:
    // no thumbnail retry, no new task.
    h.replace(view, vec![photo.clone()]).unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert!(h.ledger.is_ready(&original));
    // Another consumer of the same version joins the original.
    let again = inline("again", 2);
    let again = DemandEntry {
        source: photo.source.clone(),
        ..again
    };
    h.replace(view, vec![photo.clone(), again]).unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert_eq!(h.ledger.consumers_of(&original), 2);
    assert_eq!(h.ledger.consumers_of(&thumbnail), 0);
}

#[test]
fn a_too_large_generated_thumbnail_falls_back_to_the_original() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let photo = inline("photo", 1);
    h.replace(view, vec![photo.clone()]).unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    h.ledger
        .complete_task(job, published(DISPLAY_PREVIEW_ENTRY_MAX_BYTES + 1, 1));
    let effects = h.ledger.take_effects();
    let original = keyed(&photo, Rendition::InlineOriginal);
    assert!(effects.contains(&DemandEffect::DiscardStaging { job }));
    assert_eq!(
        fallbacks(&effects),
        vec![(work(&photo), original.clone(), SettledReason::TooLarge)]
    );
    assert_eq!(h.ledger.cache_digest(&work(&photo)), None);
    let starts = started(&effects);
    assert_eq!(starts[0].1, original);
    // The original itself is never `TooLarge`.
    h.ledger.complete_task(
        starts[0].0,
        published(DISPLAY_PREVIEW_ENTRY_MAX_BYTES + 1, 2),
    );
    assert!(h.ledger.is_ready(&original));
}

#[test]
fn a_failed_original_settles_failed_without_another_fallback() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let gif = inline("gif", 1);
    h.projection
        .facts
        .insert(gif.source.event_id.clone(), facts(MediaShape::Animated));
    h.replace(view, vec![gif.clone()]).unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    h.ledger.complete_task(job, TaskOutcome::Failed);
    let effects = h.ledger.take_effects();
    assert!(fallbacks(&effects).is_empty());
    assert!(effects.contains(&DemandEffect::WorkSettled {
        work: keyed(&gif, Rendition::InlineOriginal),
        reason: SettledReason::Failed,
    }));
}

#[test]
fn a_quote_thumbnail_falls_back_to_the_original_at_480x360() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let q = quote("$reply", 1, "$quoted");
    h.replace(view, vec![q.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts[0].1, keyed(&q, Rendition::QuoteThumbnail));
    h.ledger.complete_task(starts[0].0, TaskOutcome::Failed);
    let effects = h.ledger.take_effects();
    assert_eq!(
        fallbacks(&effects),
        vec![(
            keyed(&q, Rendition::QuoteThumbnail),
            keyed(&q, Rendition::QuoteOriginal),
            SettledReason::Failed
        )]
    );
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, DemandEffect::QuoteReleased { .. })),
        "a fallback keeps the quote's consumers"
    );
    assert_eq!(started(&effects)[0].1, keyed(&q, Rendition::QuoteOriginal));
}

#[test]
fn an_interim_inline_consumer_selects_and_falls_back_like_replace_demand() {
    let mut h = Harness::new();
    let source = SourceVersion::new("$interim", 1);
    let id = h
        .ledger
        .request_interim(
            source.clone(),
            DisplayPurpose::InlineMedia,
            &facts(MediaShape::LosslessStill),
        )
        .unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts[0].1.rendition, Rendition::InlineOriginal);
    h.ledger.complete_task(starts[0].0, published(MIB, 1));
    assert!(h.ledger.release_interim(id));
    let still = SourceVersion::new("$still", 1);
    h.ledger
        .request_interim(
            still.clone(),
            DisplayPurpose::InlineMedia,
            &MediaFacts::default(),
        )
        .unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    h.ledger.complete_task(job, TaskOutcome::Failed);
    let starts = started(&h.ledger.take_effects());
    assert_eq!(
        starts[0].1,
        WorkKey {
            source: still,
            rendition: Rendition::InlineOriginal,
        }
    );
}

// ----- shared caches (owner decision point 5) ------------------------------

#[test]
fn quote_state_is_dropped_when_its_last_grant_goes() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let q1 = quote("$r1", 1, "$quoted");
    let q2 = quote("$r2", 2, "$quoted");
    h.replace(view, vec![q1.clone(), q2.clone()]).unwrap();
    h.settle();
    h.replace(view, vec![q2.clone()]).unwrap();
    assert!(
        !h.settle()
            .iter()
            .any(|effect| matches!(effect, DemandEffect::QuoteReleased { .. }))
    );
    h.replace(view, vec![]).unwrap();
    let effects = h.settle();
    assert_eq!(
        effects
            .iter()
            .filter(|effect| matches!(effect, DemandEffect::QuoteReleased { .. }))
            .collect::<Vec<_>>(),
        vec![&DemandEffect::QuoteReleased {
            source: q1.source.clone()
        }]
    );
    // An inline release is not a quote release.
    h.replace(view, vec![inline("row", 3)]).unwrap();
    h.settle();
    h.replace(view, vec![]).unwrap();
    assert!(
        !h.settle()
            .iter()
            .any(|effect| matches!(effect, DemandEffect::QuoteReleased { .. }))
    );
    // View close is a last-grant exit too.
    h.replace(view, vec![q1.clone()]).unwrap();
    h.settle();
    h.ledger.close_view(view);
    assert!(
        h.settle()
            .contains(&DemandEffect::QuoteReleased { source: q1.source })
    );
}

#[test]
fn evict_unpinned_reaps_the_cache_index_left_by_scrolling() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let png = |row: &str, attachment| {
        let entry = inline(row, attachment);
        (entry.clone(), keyed(&entry, Rendition::InlineOriginal))
    };
    // Scroll past 20 rows, thumbnails and original-derived entries alike.
    let mut keys = Vec::new();
    for index in 0..20u64 {
        let row = format!("r{index}");
        let entry = inline(&row, index);
        if index % 2 == 0 {
            h.projection.facts.insert(
                entry.source.event_id.clone(),
                facts(MediaShape::LosslessStill),
            );
            keys.push(png(&row, index).1);
        } else {
            keys.push(work(&entry));
        }
        h.replace(view, vec![entry]).unwrap();
        h.settle();
    }
    assert_eq!(h.counts().cache_entries, 20);
    // The last row is still visible; everything else is unpinned history.
    let reclaimed = h.ledger.evict_unpinned();
    assert_eq!(reclaimed.len(), 19);
    assert!(!reclaimed.contains(&keys[19]));
    assert_eq!(h.counts().cache_entries, 1);
    assert!(h.ledger.cache_digest(&keys[19]).is_some());
    h.replace(view, vec![]).unwrap();
    h.settle();
    assert_eq!(h.ledger.evict_unpinned(), vec![keys[19].clone()]);
    assert_eq!(h.counts().cache_entries, 0);
}

// Audit round 6, point 1: publication settles the reservation to the real
// size and re-checks admission; an entry that no longer fits stays pending.
#[test]
fn a_publication_that_no_longer_fits_stays_pending_until_it_fits() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let a = inline("a", 1);
    let b = inline("b", 2);
    let c = inline("c", 3);
    h.projection.facts.insert(
        a.source.event_id.clone(),
        with_size(facts(MediaShape::Animated), Some(240 * MIB)),
    );
    for entry in [&b, &c] {
        h.projection.facts.insert(
            entry.source.event_id.clone(),
            with_size(facts(MediaShape::Animated), None),
        );
    }
    h.replace(view, vec![a.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    h.ledger.complete_task(starts[0].0, published(240 * MIB, 1));
    h.ledger.take_effects();
    // Each unknown size reserves 4 MiB, which fits beside the 240 MiB.
    h.replace(view, vec![a.clone(), b.clone(), c.clone()])
        .unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 2);
    assert_eq!(h.counts().pinned_bytes, 248 * MIB);
    let (ob, oc) = (
        keyed(&b, Rendition::InlineOriginal),
        keyed(&c, Rendition::InlineOriginal),
    );
    // Both publish at 300 MiB: neither becomes ready beside `a`, neither
    // is rejected or settled, and the reservations are returned.
    for (job, _) in &starts {
        assert!(h.ledger.complete_task(*job, published(300 * MIB, 2)));
    }
    let effects = h.ledger.take_effects();
    assert!(
        !effects.iter().any(|effect| matches!(
            effect,
            DemandEffect::ReadyPublished { .. } | DemandEffect::WorkSettled { .. }
        )),
        "{effects:?}"
    );
    assert!(h.ledger.is_deferred(&ob));
    assert!(h.ledger.is_deferred(&oc));
    assert_eq!(h.counts().pinned_bytes, 240 * MIB);
    // With `a` gone and nothing pinned, `b` goes in alone, over the cap,
    // from its published entry (no new task); `c` waits.
    h.replace(view, vec![b.clone(), c.clone()]).unwrap();
    let effects = h.ledger.take_effects();
    assert!(started(&effects).is_empty());
    assert!(effects.contains(&DemandEffect::ReadyPublished {
        work: ob.clone(),
        from_cache: true,
    }));
    assert!(h.ledger.is_ready(&ob));
    assert!(h.ledger.is_deferred(&oc));
    assert_eq!(h.counts().pinned_bytes, 300 * MIB);
    h.replace(view, vec![c.clone()]).unwrap();
    assert!(h.ledger.is_ready(&oc));
    assert_eq!(h.counts().pinned_bytes, 300 * MIB);
}

// Audit round 6, point 2: the last-quote transition is judged after the
// whole replacement is applied.
#[test]
fn a_quote_moving_between_slots_in_one_replace_is_not_released() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let q1 = quote("$r1", 1, "$quoted");
    let q2 = quote("$r2", 2, "$quoted");
    let quote_released = |effects: &[DemandEffect]| {
        effects
            .iter()
            .filter(|effect| matches!(effect, DemandEffect::QuoteReleased { .. }))
            .count()
    };
    h.replace(view, vec![q1.clone()]).unwrap();
    h.settle();
    // `$r1` leaves while `$r2`, quoting the same event, enters.
    h.replace(view, vec![q2.clone()]).unwrap();
    assert_eq!(quote_released(&h.settle()), 0);
    assert_eq!(
        h.ledger
            .consumers_of(&keyed(&q2, Rendition::QuoteThumbnail)),
        1
    );
    // The same slot re-added under a new attachment is not a release either.
    let q2_again = quote("$r2", 3, "$quoted");
    h.replace(view, vec![q2_again]).unwrap();
    assert_eq!(quote_released(&h.settle()), 0);
    // The last grant going is one release.
    h.replace(view, vec![]).unwrap();
    assert_eq!(quote_released(&h.settle()), 1);
}

// Audit round 6, point 3: a non-image (video poster) never falls back to
// its original, which is not an image.
#[test]
fn a_failed_or_too_large_poster_settles_without_an_original_fallback() {
    for (outcome, reason) in [
        (TaskOutcome::Failed, SettledReason::Failed),
        (
            published(DISPLAY_PREVIEW_ENTRY_MAX_BYTES + 1, 1),
            SettledReason::TooLarge,
        ),
    ] {
        let mut h = Harness::new();
        let view = h.open(1, 0, "!a:example.invalid");
        let video = inline("video", 1);
        let quoting = quote("$r", 2, "$video");
        for entry in [&video, &quoting] {
            h.projection.facts.insert(
                entry.source.event_id.clone(),
                with_size(facts(MediaShape::Other), Some(50 * MIB)),
            );
        }
        h.replace(view, vec![video.clone(), quoting.clone()])
            .unwrap();
        let starts = started(&h.ledger.take_effects());
        assert_eq!(
            starts
                .iter()
                .map(|(_, work)| work.clone())
                .collect::<Vec<_>>(),
            vec![
                keyed(&video, Rendition::InlineThumbnail),
                keyed(&quoting, Rendition::QuoteThumbnail),
            ]
        );
        for (job, work) in &starts {
            assert!(h.ledger.complete_task(*job, outcome.clone()));
            let effects = h.ledger.take_effects();
            assert!(fallbacks(&effects).is_empty(), "{effects:?}");
            assert!(started(&effects).is_empty(), "{effects:?}");
            assert!(effects.contains(&DemandEffect::WorkSettled {
                work: work.clone(),
                reason,
            }));
        }
        assert_eq!(h.counts().pinned_bytes, 0);
    }
}

// Audit round 6, point 4: a huge declared size cannot wrap the admission
// comparison into a fit.
#[test]
fn a_declared_size_near_u64_max_is_deferred_beside_a_pinned_entry() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let small = inline("small", 1);
    let huge = inline("huge", 2);
    h.projection.facts.insert(
        huge.source.event_id.clone(),
        with_size(facts(MediaShape::Animated), Some(u64::MAX)),
    );
    h.replace(view, vec![small.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    h.ledger.complete_task(starts[0].0, published(MIB, 1));
    h.ledger.take_effects();
    h.replace(view, vec![small, huge.clone()]).unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert!(
        h.ledger
            .is_deferred(&keyed(&huge, Rendition::InlineOriginal))
    );
    assert_eq!(h.counts().pinned_bytes, MIB);
}

// ----- #2605 A1–A3: ownership model for provider GIFs, custom emoji and
// gallery previews ---------------------------------------------------------

fn new_purpose_entry(
    row: &str,
    slot: &str,
    attachment: u64,
    source: &str,
    revision: u64,
    purpose: DisplayPurpose,
) -> DemandEntry {
    DemandEntry {
        slot: SlotKey::new(row, slot),
        attachment: AttachmentId(attachment),
        source: SourceVersion::new(source, revision),
        purpose,
    }
}

#[test]
fn a1_provider_gif_admits_five_and_eight_mib_and_refuses_over_eight_mib() {
    use koushi_core::display_demand::PROVIDER_GIF_ENTRY_MAX_BYTES;
    assert_eq!(PROVIDER_GIF_ENTRY_MAX_BYTES, 8 * MIB);

    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let gif = |name: &str, attachment: u64| {
        new_purpose_entry(
            "$row",
            "gif:0",
            attachment,
            &format!("gif:https://media.giphy.com/media/{name}/giphy.gif"),
            0,
            DisplayPurpose::ProviderGif,
        )
    };

    // 5 MiB is above the generic 4 MiB preview rule but valid for the
    // provider-GIF purpose.
    let five = gif("five", 1);
    h.replace(view, vec![five.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].1.rendition, Rendition::GifRemote);
    assert!(h.ledger.complete_task(starts[0].0, published(5 * MIB, 1)));
    assert!(
        h.ledger
            .take_effects()
            .contains(&DemandEffect::ReadyPublished {
                work: work(&five),
                from_cache: false,
            })
    );
    assert!(h.ledger.is_ready(&work(&five)));
    assert_eq!(h.counts().pinned_bytes, 5 * MIB);

    // The exact 8 MiB class boundary is admitted.
    let eight = gif("eight", 2);
    h.replace(view, vec![eight.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 1);
    assert!(h.ledger.complete_task(starts[0].0, published(8 * MIB, 2)));
    assert!(h.ledger.is_ready(&work(&eight)));
    assert_eq!(h.counts().pinned_bytes, 8 * MIB);

    // One byte over the class cap is refused with the typed TooLarge result.
    let over = gif("over", 3);
    h.replace(view, vec![over.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 1);
    assert!(
        h.ledger
            .complete_task(starts[0].0, published(8 * MIB + 1, 3))
    );
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::DiscardStaging { job: starts[0].0 }));
    assert!(effects.contains(&DemandEffect::WorkSettled {
        work: work(&over),
        reason: SettledReason::TooLarge,
    }));
    assert!(!h.ledger.is_ready(&work(&over)));
    assert_eq!(h.ledger.cache_digest(&work(&over)), None);
    assert_eq!(h.counts().pinned_bytes, 0);
}

#[test]
fn a2_one_emoji_rendition_shares_one_job_across_body_reaction_and_picker() {
    const EMOJI: &str = "mxc://example.invalid/original-emoji";
    let source = SourceVersion::new(format!("emoji:{EMOJI}"), 0);
    let entry = |row: &str, slot: &str, attachment: u64| DemandEntry {
        slot: SlotKey::new(row, slot),
        attachment: AttachmentId(attachment),
        source: source.clone(),
        purpose: DisplayPurpose::ImagePackEmoji,
    };

    let mut h = Harness::new();
    let pane_a = h.open(1, 0, "!a:example.invalid");
    let pane_b = h.open(1, 1, "!a:example.invalid");
    let body0 = entry("$row", "body:0", 1);
    let body1 = entry("$row", "body:1", 2);
    let reaction_slot = format!("reaction:{EMOJI}");
    let reaction = entry("$row-b", &reaction_slot, 3);

    let shared = WorkKey {
        source: source.clone(),
        rendition: Rendition::Thumbnail,
    };
    h.replace(pane_a, vec![body0.clone(), body1.clone()])
        .unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(
        starts.len(),
        1,
        "two identical body occurrences share one job"
    );
    assert_eq!(starts[0].1, shared);
    assert_eq!(starts[0].1.rendition, Rendition::Thumbnail);
    h.replace(pane_b, vec![reaction.clone()]).unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    let picker = h
        .ledger
        .request_interim(
            source.clone(),
            DisplayPurpose::ImagePackEmoji,
            &MediaFacts::default(),
        )
        .unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());

    assert_eq!(h.ledger.job_of(&shared), Some(starts[0].0));
    assert_eq!(h.ledger.consumers_of(&shared), 4);
    assert!(h.ledger.complete_task(starts[0].0, published(4096, 7)));
    h.ledger.take_effects();
    assert!(h.ledger.is_ready(&shared));
    assert_eq!(h.counts().pinned_bytes, 4096);

    // Order 1 (picker-first): releasing the picker and some row uses keeps the
    // publication live until the final row grant leaves.
    assert!(h.ledger.release_interim(picker));
    assert!(h.ledger.take_effects().is_empty());
    assert!(h.ledger.is_ready(&shared));
    assert_eq!(h.ledger.consumers_of(&shared), 3);
    h.replace(pane_a, vec![body1.clone()]).unwrap();
    assert!(h.ledger.take_effects().is_empty());
    assert!(h.ledger.is_ready(&shared));
    assert_eq!(h.ledger.consumers_of(&shared), 2);
    assert!(h.ledger.close_view(pane_b));
    assert!(h.ledger.take_effects().is_empty());
    assert!(h.ledger.is_ready(&shared));
    assert_eq!(h.ledger.consumers_of(&shared), 1);
    h.replace(pane_a, Vec::new()).unwrap();
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::WithdrawReady {
        work: shared.clone()
    }));
    assert_eq!(h.counts().live_grants, 0);
    assert_eq!(h.counts().interim_consumers, 0);
    assert_eq!(h.counts().works, 0);
    assert_eq!(h.counts().pinned_bytes, 0);

    // Order 2 (rows/views-first, picker last): releasing every row use keeps
    // the publication live while the picker holds its consumer token; dropping
    // the picker last withdraws it cleanly.
    let mut h2 = Harness::new();
    let pane_a2 = h2.open(1, 0, "!a:example.invalid");
    let pane_b2 = h2.open(1, 1, "!a:example.invalid");
    h2.replace(pane_a2, vec![body0.clone(), body1.clone()])
        .unwrap();
    let starts2 = started(&h2.ledger.take_effects());
    assert_eq!(starts2.len(), 1);
    assert_eq!(starts2[0].1, shared);
    h2.replace(pane_b2, vec![reaction.clone()]).unwrap();
    assert!(started(&h2.ledger.take_effects()).is_empty());
    let picker2 = h2
        .ledger
        .request_interim(
            source.clone(),
            DisplayPurpose::ImagePackEmoji,
            &MediaFacts::default(),
        )
        .unwrap();
    assert!(started(&h2.ledger.take_effects()).is_empty());
    assert_eq!(h2.ledger.consumers_of(&shared), 4);
    assert!(h2.ledger.complete_task(starts2[0].0, published(4096, 8)));
    h2.ledger.take_effects();
    assert!(h2.ledger.is_ready(&shared));
    assert_eq!(h2.counts().pinned_bytes, 4096);

    h2.replace(pane_a2, Vec::new()).unwrap();
    assert!(h2.ledger.take_effects().is_empty());
    assert!(h2.ledger.is_ready(&shared));
    assert_eq!(h2.ledger.consumers_of(&shared), 2);
    assert!(h2.ledger.close_view(pane_b2));
    assert!(h2.ledger.take_effects().is_empty());
    assert!(h2.ledger.is_ready(&shared));
    assert_eq!(h2.counts().live_grants, 0);
    assert_eq!(h2.ledger.consumers_of(&shared), 1);
    assert_eq!(h2.counts().pinned_bytes, 4096);

    assert!(h2.ledger.release_interim(picker2));
    let effects2 = h2.ledger.take_effects();
    assert!(effects2.contains(&DemandEffect::WithdrawReady {
        work: shared.clone()
    }));
    assert_eq!(h2.counts().live_grants, 0);
    assert_eq!(h2.counts().interim_consumers, 0);
    assert_eq!(h2.counts().works, 0);
    assert_eq!(h2.counts().pinned_bytes, 0);
}

#[test]
fn a2_shared_provider_gif_joins_row_and_picker_and_releases_only_on_last_consumer() {
    let source = SourceVersion::new(
        "gif:https://media.giphy.com/media/shared/giphy.gif".to_owned(),
        0,
    );
    let row_entry = DemandEntry {
        slot: SlotKey::new("$row", "gif:0"),
        attachment: AttachmentId(1),
        source: source.clone(),
        purpose: DisplayPurpose::ProviderGif,
    };

    let shared = WorkKey {
        source: source.clone(),
        rendition: Rendition::GifRemote,
    };
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    h.replace(view, vec![row_entry.clone()]).unwrap();
    let starts = started(&h.ledger.take_effects());
    assert_eq!(starts.len(), 1);
    assert_eq!(starts[0].1, shared);
    let job = starts[0].0;
    assert_eq!(
        h.counts().pinned_bytes,
        8 * MIB,
        "row GIF job reserves 8 MiB before the picker joins"
    );
    let picker = h
        .ledger
        .request_interim(
            source.clone(),
            DisplayPurpose::ProviderGif,
            &MediaFacts::default(),
        )
        .unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert_eq!(h.ledger.consumers_of(&shared), 2);
    assert_eq!(
        h.counts().pinned_bytes,
        8 * MIB,
        "picker joining the active GIF job must not double-count the 8 MiB reservation"
    );

    // Replacing the set with the same shared key does not restart the work.
    h.replace(view, vec![row_entry.clone()]).unwrap();
    let effects = h.ledger.take_effects();
    assert!(started(&effects).is_empty());
    assert!(cancelled(&effects).is_empty());
    assert_eq!(h.ledger.consumers_of(&shared), 2);
    assert_eq!(h.counts().pinned_bytes, 8 * MIB);

    // Row exit leaves the picker's independent token.
    assert!(h.ledger.close_view(view));
    assert!(cancelled(&h.ledger.take_effects()).is_empty());
    assert_eq!(h.ledger.consumers_of(&shared), 1);
    assert_eq!(h.counts().pinned_bytes, 8 * MIB);
    // The last consumer cancels; a late result attaches nothing and writes
    // no cache entry.
    assert!(h.ledger.release_interim(picker));
    assert_eq!(cancelled(&h.ledger.take_effects()), vec![job]);
    assert_eq!(h.counts().pinned_bytes, 8 * MIB);
    assert!(!h.ledger.complete_task(job, published(1024, 1)));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::DiscardStaging { job }]
    );
    let counts = h.counts();
    assert_eq!(
        (
            counts.live_grants,
            counts.works,
            counts.ready_works,
            counts.pinned_bytes,
            counts.cache_entries,
            counts.active_tasks + counts.retiring_tasks
        ),
        (0, 0, 0, 0, 0, 0)
    );
}

#[test]
fn a1_late_completion_for_provider_gif_emoji_and_gallery_discards_only_staging() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let entries = vec![
        new_purpose_entry(
            "$row",
            "gif:0",
            1,
            "gif:https://media.giphy.com/media/late/giphy.gif",
            0,
            DisplayPurpose::ProviderGif,
        ),
        new_purpose_entry(
            "$row",
            "body:0",
            2,
            "emoji:mxc://example.invalid/late",
            0,
            DisplayPurpose::ImagePackEmoji,
        ),
        new_purpose_entry(
            "$gallery",
            "gallery",
            3,
            "$gallery",
            1,
            DisplayPurpose::GalleryPreview,
        ),
    ];
    h.replace(view, entries).unwrap();
    let jobs: Vec<JobId> = started(&h.ledger.take_effects())
        .into_iter()
        .map(|(job, _)| job)
        .collect();
    assert_eq!(jobs.len(), 3, "all three purposes start one task each");

    h.replace(view, Vec::new()).unwrap();
    let effects = h.ledger.take_effects();
    let mut cancelled_jobs = cancelled(&effects);
    cancelled_jobs.sort();
    let mut expected = jobs.clone();
    expected.sort();
    assert_eq!(cancelled_jobs, expected);
    assert_eq!(
        h.counts().active_tasks + h.counts().retiring_tasks,
        3,
        "cancelled work stays counted until it settles"
    );

    for job in jobs {
        assert!(!h.ledger.complete_task(job, published(8 * MIB, 99)));
        assert_eq!(
            h.ledger.take_effects(),
            vec![DemandEffect::DiscardStaging { job }]
        );
    }
    assert_eq!(h.counts(), open_view_only());
    assert_eq!(h.counts().cache_entries, 0);
}

#[test]
fn a1_new_thumbnail_only_purposes_never_authorize_an_original_open() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let entries = vec![
        new_purpose_entry(
            "$row",
            "gif:0",
            1,
            "gif:https://media.giphy.com/media/no-open/giphy.gif",
            0,
            DisplayPurpose::ProviderGif,
        ),
        new_purpose_entry(
            "$row",
            "body:0",
            2,
            "emoji:mxc://example.invalid/no-open",
            0,
            DisplayPurpose::ImagePackEmoji,
        ),
        new_purpose_entry(
            "$gallery",
            "gallery",
            3,
            "$gallery",
            1,
            DisplayPurpose::GalleryPreview,
        ),
    ];
    h.replace(view, entries.clone()).unwrap();
    h.ledger.take_effects();
    for entry in &entries {
        for attachment in [entry.attachment, AttachmentId(entry.attachment.0 + 100)] {
            assert!(
                matches!(
                    h.ledger.open_from_row(
                        view,
                        &entry.slot,
                        attachment,
                        &entry.source,
                        &h.projection,
                    ),
                    OpenOutcome::Unavailable(SourceValidity::Unauthorized)
                ),
                "{:?} is thumbnail-only (attachment {:?})",
                entry.purpose,
                attachment
            );
        }
    }
    assert!(h.ledger.take_effects().is_empty());
    assert_eq!(h.counts().handles, 0);
}

#[test]
fn a3_row_exit_keeps_explicit_viewer_and_save_handles_and_late_arrival_releases() {
    let mut h = Harness::new();
    let view = h.open(1, 0, "!a:example.invalid");
    let slot = inline("$r1", 1);
    h.replace(view, vec![slot.clone()]).unwrap();
    let job = started(&h.ledger.take_effects())[0].0;
    assert!(h.ledger.complete_task(job, published(1024, 11)));
    h.ledger.take_effects();

    let (viewer, preview_pinned) = match h.ledger.open_from_row(
        view,
        &slot.slot,
        slot.attachment,
        &slot.source,
        &h.projection,
    ) {
        OpenOutcome::Handle {
            handle,
            preview_pinned,
        } => (handle, preview_pinned),
        other => panic!("unexpected open outcome: {other:?}"),
    };
    assert!(preview_pinned);
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::StartOriginal {
            handle: viewer,
            source: slot.source.clone(),
        }]
    );
    let save = h.ledger.accept_save(viewer).expect("save accepted");
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::StartOriginal {
            handle: save,
            source: slot.source.clone(),
        }]
    );
    assert!(h.ledger.original_settled(viewer, &slot.source));
    assert!(h.ledger.original_settled(save, &slot.source));
    h.ledger.take_effects();

    // The row leaving the viewport ends only the display grant; both
    // explicit consumers keep their own handles and the preview bytes.
    assert!(h.ledger.close_view(view));
    let effects = h.ledger.take_effects();
    assert!(effects.iter().all(|effect| !matches!(
        effect,
        DemandEffect::CancelOriginal { .. } | DemandEffect::ReleaseOriginal { .. }
    )));
    assert_eq!(h.counts().live_grants, 0);
    assert_eq!(h.counts().handles, 2);
    assert!(h.ledger.handle_acquired(viewer));
    assert!(h.ledger.handle_acquired(save));
    assert_eq!(h.ledger.handle_preview_digest(viewer), Some(11));
    assert_eq!(h.ledger.handle_preview_digest(save), Some(11));

    assert!(h.ledger.close_handle(viewer));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseOriginal { handle: viewer }]
    );
    assert!(!h.ledger.close_handle(viewer), "duplicate close is a no-op");
    assert!(h.ledger.handle_acquired(save), "save outlives the viewer");
    assert!(h.ledger.close_handle(save));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseOriginal { handle: save }]
    );
    // A late arrival for a closed handle is released on arrival.
    assert!(!h.ledger.original_settled(viewer, &slot.source));
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseLateAcquisition { handle: viewer }]
    );
    assert_eq!(h.counts().handles, 0);
}

/// #2605 AC3: Sharing across body occurrences, reaction, picker, provider GIF,
/// row + composer quote, gallery + viewer, and viewer + save. Replacing a set
/// with the same shared key must not restart work.
#[test]
fn ac3_shared_rendition_uses_one_job_and_cache_entry_across_rows_picker_and_save() {
    use koushi_core::display_demand::DisplaySurface;

    let mut h = Harness::new();
    let emoji_src = SourceVersion::new("emoji:mxc://example.invalid/ac3-shared", 0);
    let pane_a = h.open(1, 0, "!room:example.invalid");
    let pane_b = h.open(1, 1, "!room:example.invalid");

    // 4 uses of one emoji rendition: twice in body in pane A, once in reaction
    // in pane B, and once in an independent picker consumer.
    let body0 = new_purpose_entry(
        "$r1",
        "body:0",
        1,
        &emoji_src.event_id,
        0,
        DisplayPurpose::ImagePackEmoji,
    );
    let body1 = new_purpose_entry(
        "$r1",
        "body:1",
        2,
        &emoji_src.event_id,
        0,
        DisplayPurpose::ImagePackEmoji,
    );
    let react = new_purpose_entry(
        "$r2",
        "reaction:mxc://example.invalid/ac3-shared",
        3,
        &emoji_src.event_id,
        0,
        DisplayPurpose::ImagePackEmoji,
    );

    h.replace(pane_a, vec![body0.clone(), body1.clone()])
        .unwrap();
    let jobs = started(&h.ledger.take_effects());
    assert_eq!(jobs.len(), 1, "two body occurrences share one fetch");
    let job = jobs[0].0;

    h.replace(pane_b, vec![react.clone()]).unwrap();
    assert!(
        started(&h.ledger.take_effects()).is_empty(),
        "reaction joins same fetch"
    );

    let picker = h
        .ledger
        .request_interim(
            emoji_src.clone(),
            DisplayPurpose::ImagePackEmoji,
            &MediaFacts::default(),
        )
        .unwrap();
    assert!(
        started(&h.ledger.take_effects()).is_empty(),
        "picker joins same fetch"
    );
    assert_eq!(h.counts().live_grants, 3, "three row slots granted");
    assert_eq!(h.counts().active_tasks, 1, "exactly one underlying job");

    // Replacing with the same shared key (new order / no-op) must not restart work.
    h.replace(pane_a, vec![body1.clone(), body0.clone()])
        .unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());

    assert!(h.ledger.complete_task(job, published(2048, 301)));
    h.ledger.take_effects();
    assert_eq!(
        h.counts().pinned_bytes,
        2048,
        "one underlying cache entry charged"
    );

    // Release order 1: rows first, picker remains rendering, then picker drops all holds.
    h.replace(pane_a, Vec::new()).unwrap();
    h.replace(pane_b, Vec::new()).unwrap();
    let effects = h.ledger.take_effects();
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, DemandEffect::WithdrawReady { .. })),
        "picker still holds the shared entry after last row exits"
    );
    assert_eq!(h.counts().pinned_bytes, 2048);
    assert!(h.ledger.release_interim(picker));
    assert!(
        h.ledger
            .take_effects()
            .iter()
            .any(|e| matches!(e, DemandEffect::WithdrawReady { .. })),
        "releasing final picker consumer drops publication and pin"
    );
    assert_eq!(h.counts().pinned_bytes, 0);

    // Release order 2: picker first, rows remain rendering, then last row drops all holds.
    let picker2 = h
        .ledger
        .request_interim(
            emoji_src.clone(),
            DisplayPurpose::ImagePackEmoji,
            &MediaFacts::default(),
        )
        .unwrap();
    h.ledger.take_effects();
    h.replace(pane_a, vec![body0.clone()]).unwrap();
    h.ledger.take_effects();
    assert!(h.ledger.release_interim(picker2));
    assert!(
        !h.ledger
            .take_effects()
            .iter()
            .any(|e| matches!(e, DemandEffect::WithdrawReady { .. })),
        "row still renders after picker closes"
    );
    h.replace(pane_a, Vec::new()).unwrap();
    assert!(
        h.ledger
            .take_effects()
            .iter()
            .any(|e| matches!(e, DemandEffect::WithdrawReady { .. })),
        "last row exit drops all holds"
    );
    assert_eq!(h.counts().pinned_bytes, 0);

    // Shared provider GIF across row and picker.
    let gif_src = SourceVersion::new("gif:https://media.giphy.com/media/ac3/giphy.gif", 0);
    let gif_slot = new_purpose_entry(
        "$r1",
        "gif:0",
        10,
        &gif_src.event_id,
        0,
        DisplayPurpose::ProviderGif,
    );
    h.replace(pane_a, vec![gif_slot.clone()]).unwrap();
    let gif_job = started(&h.ledger.take_effects())[0].0;
    let gif_picker = h
        .ledger
        .request_interim(
            gif_src.clone(),
            DisplayPurpose::ProviderGif,
            &MediaFacts::default(),
        )
        .unwrap();
    assert!(started(&h.ledger.take_effects()).is_empty());
    assert!(
        h.ledger
            .complete_task(gif_job, published(5 * 1024 * 1024, 302))
    );
    h.ledger.take_effects();
    h.replace(pane_a, Vec::new()).unwrap();
    h.ledger.take_effects();
    assert_eq!(h.counts().pinned_bytes, 5 * 1024 * 1024);
    assert!(h.ledger.release_interim(gif_picker));
    h.ledger.take_effects();
    assert_eq!(h.counts().pinned_bytes, 0);

    // Row quote + composer quote share one job.
    let row_quote = quote("$r1", 20, "$quoted");
    let composer_quote = DemandEntry {
        slot: SlotKey::new("$quoted", "composer"),
        attachment: AttachmentId(21),
        source: SourceVersion::new("$quoted", 1),
        purpose: DisplayPurpose::QuoteThumbnail,
    };
    h.replace(pane_a, vec![row_quote, composer_quote.clone()])
        .unwrap();
    let q_jobs = started(&h.ledger.take_effects());
    assert_eq!(q_jobs.len(), 1, "row and composer quote share one job");
    assert!(h.ledger.complete_task(q_jobs[0].0, published(4096, 303)));
    h.ledger.take_effects();
    h.replace(pane_a, vec![composer_quote]).unwrap();
    assert!(
        !h.ledger
            .take_effects()
            .iter()
            .any(|e| matches!(e, DemandEffect::WithdrawReady { .. }))
    );
    h.replace(pane_a, Vec::new()).unwrap();
    h.ledger.take_effects();
    assert_eq!(h.counts().pinned_bytes, 0);

    // Gallery surface view coexists with timeline view on same pane + room,
    // and viewer + save handles survive gallery exit independently.
    let gallery_view = h
        .ledger
        .open_view(
            ViewScope {
                connection: ConnectionId(1),
                pane: PaneId(0),
                surface: DisplaySurface::Gallery,
                timeline: timeline("!room:example.invalid"),
                actor_generation: 1,
                timeline_generation: 1,
            },
            T0,
        )
        .expect("gallery view coexists on same pane and timeline");
    let gal_slot = new_purpose_entry(
        "$gal1",
        "gallery",
        30,
        "$gal1",
        1,
        DisplayPurpose::GalleryPreview,
    );
    h.replace(gallery_view, vec![gal_slot]).unwrap();
    let gal_job = started(&h.ledger.take_effects())[0].0;
    assert!(h.ledger.complete_task(gal_job, published(1024, 304)));
    h.ledger.take_effects();
    let viewer = match h.ledger.open_explicit(
        HandleKind::Viewer,
        &SourceVersion::new("$gal1", 1),
        &h.projection,
    ) {
        OpenOutcome::Handle { handle, .. } => handle,
        other => panic!("expected viewer handle, got {other:?}"),
    };
    let save = h
        .ledger
        .accept_save(viewer)
        .expect("save accepted from viewer");
    h.ledger.take_effects();
    assert!(h.ledger.close_view(gallery_view));
    h.ledger.take_effects();
    assert_eq!(
        h.counts().handles,
        2,
        "viewer and save survive gallery close"
    );
    assert!(h.ledger.close_handle(viewer));
    assert_eq!(h.counts().handles, 1, "save survives viewer close");
    assert!(h.ledger.close_handle(save));
    assert_eq!(h.counts().handles, 0);
}

/// #2605 AC6: Bounds at every independent limit and one beyond — 8/9 views,
/// 256/257 entries, 6/7 active, 16/17 unsettled with mixed kinds, display
/// budget (256 MiB) + lone oversized original, and per-kind thumbnail caches
/// (pack 256 / 16 MiB / 2 MiB; GIF 128 / 24 MiB / 8 MiB; valid GIF > 4 MiB).
#[test]
fn ac6_bounds_views_entries_tasks_disk_and_thumbnail_caches_at_each_limit() {
    use koushi_core::display_demand::{
        DISPLAY_PINNED_BYTES_MAX, DISPLAY_TASKS_ACTIVE_MAX, DISPLAY_TASKS_UNSETTLED_MAX,
        DisplaySurface, PROVIDER_GIF_ENTRY_MAX_BYTES, TIMELINE_DEMAND_SET_ENTRIES_MAX,
        TIMELINE_DEMAND_VIEWS_MAX,
    };

    let mut h = Harness::new();
    // 1. 8 views admitted across timeline/gallery surfaces, 9th refused with ViewCapacity.
    let mut views = Vec::new();
    for i in 0..TIMELINE_DEMAND_VIEWS_MAX {
        let surface = if i % 2 == 0 {
            DisplaySurface::Timeline
        } else {
            DisplaySurface::Gallery
        };
        let v = h
            .ledger
            .open_view(
                ViewScope {
                    connection: ConnectionId(1),
                    pane: PaneId(i as u64),
                    surface,
                    timeline: timeline("!room:example.invalid"),
                    actor_generation: 1,
                    timeline_generation: 1,
                },
                T0,
            )
            .expect("up to 8 views admitted");
        views.push(v);
    }
    assert_eq!(
        h.ledger
            .open_view(scope(1, 99, "!room:example.invalid"), T0),
        Err(DemandError::ViewCapacity)
    );

    // 2. 256 entries admitted; 257 entries refused with DemandSetTooLarge and empties that view.
    let v0 = views[0];
    let entries_256: Vec<DemandEntry> = (0..TIMELINE_DEMAND_SET_ENTRIES_MAX)
        .map(|i| {
            new_purpose_entry(
                &format!("$r{i}"),
                "body:0",
                (i + 1) as u64,
                &format!("emoji:mxc://example.invalid/e{i}"),
                0,
                DisplayPurpose::ImagePackEmoji,
            )
        })
        .collect();
    h.replace(v0, entries_256.clone()).unwrap();
    assert_eq!(h.counts().live_grants, 256);
    assert_eq!(h.counts().active_tasks, DISPLAY_TASKS_ACTIVE_MAX);
    assert_eq!(h.counts().deferred_works, 256 - DISPLAY_TASKS_ACTIVE_MAX);

    let mut entries_257 = entries_256;
    entries_257.push(new_purpose_entry(
        "$r256",
        "body:0",
        257,
        "emoji:mxc://example.invalid/e256",
        0,
        DisplayPurpose::ImagePackEmoji,
    ));
    assert_eq!(
        h.replace(v0, entries_257),
        Err(DemandError::DemandSetTooLarge)
    );
    assert_eq!(
        h.counts().live_grants,
        0,
        "oversized direct replacement empties that view"
    );
    // Cancelled tasks remain counted as retiring until settlement.
    assert_eq!(h.counts().retiring_tasks, DISPLAY_TASKS_ACTIVE_MAX);
    h.settle();
    assert_eq!(h.counts().retiring_tasks, 0);

    // 3. Mixed kinds (InlineMedia, ProviderGif, ImagePackEmoji, GalleryPreview):
    //    6/7 active, 16/17 unsettled with retiring jobs counted until settlement.
    let v1 = views[1]; // Gallery surface
    let mut mixed = Vec::new();
    for i in 0..7 {
        let entry = match i % 3 {
            0 => inline(&format!("$mix{i}"), (i + 100) as u64),
            1 => new_purpose_entry(
                &format!("$mix{i}"),
                "gif:0",
                (i + 100) as u64,
                &format!("gif:https://media.giphy.com/media/m{i}/giphy.gif"),
                0,
                DisplayPurpose::ProviderGif,
            ),
            _ => new_purpose_entry(
                &format!("$mix{i}"),
                "body:0",
                (i + 100) as u64,
                &format!("emoji:mxc://example.invalid/m{i}"),
                0,
                DisplayPurpose::ImagePackEmoji,
            ),
        };
        mixed.push(entry);
    }
    h.replace(v0, mixed).unwrap();
    assert_eq!(h.counts().active_tasks, 6);
    assert_eq!(h.counts().deferred_works, 1);

    let mut retiring_jobs = Vec::new();
    for round in 0..2 {
        for (job, _) in started(&h.ledger.take_effects()) {
            retiring_jobs.push(job);
        }
        h.replace(v0, Vec::new()).unwrap();
        let next_batch: Vec<DemandEntry> = (0..6)
            .map(|i| {
                new_purpose_entry(
                    &format!("$u{round}_{i}"),
                    "gallery",
                    (round * 100 + i + 500) as u64,
                    &format!("$u{round}_{i}"),
                    1,
                    DisplayPurpose::GalleryPreview,
                )
            })
            .collect();
        h.replace(v1, next_batch).unwrap();
        for (job, _) in started(&h.ledger.take_effects()) {
            retiring_jobs.push(job);
        }
        h.replace(v1, Vec::new()).unwrap();
    }
    assert!(h.counts().active_tasks + h.counts().retiring_tasks <= DISPLAY_TASKS_UNSETTLED_MAX);
    for job in retiring_jobs {
        let _ = h.ledger.complete_task(job, TaskOutcome::Cancelled);
    }
    h.settle();
    assert_eq!(h.counts().active_tasks + h.counts().retiring_tasks, 0);

    // 4. Display budget (256 MiB) + valid GIF over 4 MiB (5 MiB & 8 MiB admitted, 8 MiB + 1 refused)
    //    + lone oversized original exception.
    let gif_5m = new_purpose_entry(
        "$g5",
        "gif:0",
        900,
        "gif:https://media.giphy.com/media/g5/giphy.gif",
        0,
        DisplayPurpose::ProviderGif,
    );
    let gif_over = new_purpose_entry(
        "$g9",
        "gif:0",
        901,
        "gif:https://media.giphy.com/media/g9/giphy.gif",
        0,
        DisplayPurpose::ProviderGif,
    );
    h.replace(v0, vec![gif_5m, gif_over]).unwrap();
    let gif_jobs = started(&h.ledger.take_effects());
    assert_eq!(gif_jobs.len(), 2);
    assert!(
        h.ledger
            .complete_task(gif_jobs[0].0, published(5 * 1024 * 1024, 900))
    );
    assert!(h.ledger.complete_task(
        gif_jobs[1].0,
        published(PROVIDER_GIF_ENTRY_MAX_BYTES + 1, 901)
    ));
    let effects = h.ledger.take_effects();
    assert!(effects.iter().any(|e| matches!(
        e,
        DemandEffect::WorkSettled {
            reason: SettledReason::TooLarge,
            ..
        }
    )));
    assert_eq!(h.counts().pinned_bytes, 5 * 1024 * 1024);

    for v in views {
        h.ledger.close_view(v);
    }
    h.settle();
    let v_big = h.open(1, 0, "!big:example.invalid");
    let huge = inline("$huge-orig", 1);
    h.projection.facts.insert(
        huge.source.event_id.clone(),
        MediaFacts {
            shape: MediaShape::LosslessStill,
            sticker: false,
            encrypted: false,
            thumbnail_file_long_edge: None,
            declared_size: Some(DISPLAY_PINNED_BYTES_MAX + 1),
        },
    );
    h.replace(v_big, vec![huge]).unwrap();
    let big_jobs = started(&h.ledger.take_effects());
    assert_eq!(
        big_jobs.len(),
        1,
        "lone oversized original admitted when nothing else is pinned"
    );
    assert!(
        h.ledger
            .complete_task(big_jobs[0].0, published(DISPLAY_PINNED_BYTES_MAX + 1, 999))
    );
    assert_eq!(h.counts().pinned_bytes, DISPLAY_PINNED_BYTES_MAX + 1);
    h.ledger.close_view(v_big);
    h.settle();
    assert_eq!(h.counts().pinned_bytes, 0);
}

/// #2605 review: a timeline window generation change retires the pane's
/// timeline view but not its gallery view on the same timeline, so gallery
/// tiles keep their grants instead of churning on every window change.
#[test]
fn a_generation_change_retires_timeline_views_but_keeps_gallery_views() {
    use koushi_core::display_demand::DisplaySurface;
    let mut ledger = DisplayDemandLedger::new();
    let timeline_view = ledger
        .open_view(scope(1, 0, "!room:example.invalid"), T0)
        .expect("timeline view");
    let gallery_view = ledger
        .open_view(
            ViewScope {
                surface: DisplaySurface::Gallery,
                ..scope(1, 0, "!room:example.invalid")
            },
            T0,
        )
        .expect("gallery view on the same pane and timeline");
    let retired = ledger.generation_changed(&timeline("!room:example.invalid"), 1, 2);
    assert_eq!(retired, vec![timeline_view]);
    assert_eq!(ledger.counts().views, 1);
    assert!(
        ledger.close_view(gallery_view),
        "the gallery view stayed live"
    );
}
