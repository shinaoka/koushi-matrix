//! #2545 stage 3: headless proof of the Core display demand transitions in
//! `docs/architecture/state-machine.md`, "Display media demand and release".
//!
//! Fixed inputs and a fake resolver only: no SDK, no Matrix, no network, no
//! renderer. Each test names the contract clause it covers (Core demand rule,
//! Bounds item or Observable invariant).

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use koushi_core::display_demand::{
    CompletionDisposition, DISPLAY_PINNED_BYTES_MAX, DISPLAY_PREVIEW_ENTRY_MAX_BYTES,
    DISPLAY_TASKS_ACTIVE_MAX, DISPLAY_TASKS_UNSETTLED_MAX, DemandAttachmentId, DemandConnectionId,
    DemandEffect, DemandEntry, DemandError, DemandGenerations, DemandPaneId, DemandResolver,
    DemandSet, DemandSlotKey, DemandViewId, DisplayDemandLedger, DisplayJobId, DisplayPurpose,
    DisplayWorkKey, MediaHandleKind, MediaUnavailable, OpenOutcome, SlotAdmission,
    TIMELINE_DEMAND_SET_ENTRIES_MAX, TIMELINE_DEMAND_VIEW_EXPIRY, TIMELINE_DEMAND_VIEWS_MAX,
    TaskOutcome,
};
use koushi_core::{AccountKey, TimelineKey};

const MIB: u64 = 1024 * 1024;
const GEN: DemandGenerations = DemandGenerations {
    actor: 1,
    timeline: 1,
};

/// Rows map to a source; a quote slot shows the quoted row's source. Every
/// display rendition is "thumb", every original "original".
#[derive(Default)]
struct FakeProjection {
    sources: HashMap<String, String>,
    quotes: HashMap<String, String>,
    redacted: HashSet<String>,
    cache: HashMap<DisplayWorkKey, u64>,
}

impl FakeProjection {
    fn row(mut self, row: &str, source: &str) -> Self {
        self.sources.insert(row.into(), source.into());
        self
    }
    fn quote(mut self, row: &str, quoted_row: &str) -> Self {
        self.quotes.insert(row.into(), quoted_row.into());
        self
    }
    fn source_of(&self, row: &str) -> Option<&String> {
        if self.redacted.contains(row) {
            return None;
        }
        self.sources.get(row)
    }
}

fn thumb(source: &str, revision: u64) -> DisplayWorkKey {
    DisplayWorkKey {
        source_version: format!("{source}@{revision}"),
        rendition: "thumb".into(),
    }
}

fn original(source: &str, revision: u64) -> DisplayWorkKey {
    DisplayWorkKey {
        source_version: format!("{source}@{revision}"),
        rendition: "original".into(),
    }
}

impl DemandResolver for FakeProjection {
    fn resolve_display(&self, _key: &TimelineKey, entry: &DemandEntry) -> Option<DisplayWorkKey> {
        let row = match entry.purpose {
            DisplayPurpose::QuoteThumbnail => self.quotes.get(&entry.slot.row)?,
            _ => &entry.slot.row,
        };
        Some(thumb(self.source_of(row)?, entry.source_revision))
    }
    fn resolve_original(
        &self,
        _key: &TimelineKey,
        row: &str,
        source_revision: u64,
    ) -> Option<DisplayWorkKey> {
        Some(original(self.source_of(row)?, source_revision))
    }
    fn validated_cache_bytes(&self, work: &DisplayWorkKey) -> Option<u64> {
        self.cache.get(work).copied()
    }
}

fn key(room: &str) -> TimelineKey {
    TimelineKey::room(AccountKey("@alice:example.invalid".into()), room)
}

fn image(row: &str, attachment: u64) -> DemandEntry {
    DemandEntry {
        slot: DemandSlotKey::new(row, "image"),
        attachment: DemandAttachmentId(attachment),
        source_revision: 1,
        purpose: DisplayPurpose::InlineImage,
    }
}

fn quote(row: &str, attachment: u64) -> DemandEntry {
    DemandEntry {
        slot: DemandSlotKey::new(row, "quote"),
        attachment: DemandAttachmentId(attachment),
        source_revision: 1,
        purpose: DisplayPurpose::QuoteThumbnail,
    }
}

fn set(revision: u64, entries: Vec<DemandEntry>) -> DemandSet {
    DemandSet { revision, entries }
}

struct Harness {
    ledger: DisplayDemandLedger,
    now: Instant,
}

impl Harness {
    fn new() -> Self {
        Self {
            ledger: DisplayDemandLedger::new(),
            now: Instant::now(),
        }
    }
    fn open(&mut self, connection: u64, pane: &str, room: &str) -> DemandViewId {
        self.ledger
            .open_view(
                DemandConnectionId(connection),
                DemandPaneId(pane.into()),
                key(room),
                GEN,
                self.now,
            )
            .expect("view opens")
    }
    fn replace(
        &mut self,
        view: DemandViewId,
        demand: DemandSet,
        projection: &FakeProjection,
    ) -> Result<(), DemandError> {
        self.ledger
            .replace(view, GEN, demand, projection, self.now)
            .map(|_| ())
    }
    fn started(&mut self) -> Vec<(DisplayJobId, DisplayWorkKey)> {
        self.ledger
            .take_effects()
            .into_iter()
            .filter_map(|effect| match effect {
                DemandEffect::StartTask { job, work } => Some((job, work)),
                _ => None,
            })
            .collect()
    }
}

/// Many synthetic rows, each with its own source.
fn rows(count: usize) -> FakeProjection {
    let mut projection = FakeProjection::default();
    for index in 0..count {
        projection
            .sources
            .insert(format!("$row{index}"), format!("mxc://src/{index}"));
    }
    projection
}

fn images(range: std::ops::Range<usize>, attachment_base: u64) -> Vec<DemandEntry> {
    range
        .map(|index| image(&format!("$row{index}"), attachment_base + index as u64))
        .collect()
}

// ---- Bounds item 3: the constants table ------------------------------------

#[test]
fn constants_match_the_contract_table() {
    assert_eq!(TIMELINE_DEMAND_VIEWS_MAX, 8);
    assert_eq!(TIMELINE_DEMAND_SET_ENTRIES_MAX, 256);
    assert_eq!(DISPLAY_TASKS_ACTIVE_MAX, 6);
    assert_eq!(DISPLAY_TASKS_UNSETTLED_MAX, 16);
    assert_eq!(DISPLAY_PREVIEW_ENTRY_MAX_BYTES, 4 * MIB);
    assert_eq!(DISPLAY_PINNED_BYTES_MAX, 256 * MIB);
    assert_eq!(TIMELINE_DEMAND_VIEW_EXPIRY, Duration::from_secs(60));
}

// ---- Invariant 1: visible-only demand, shared quote --------------------------

#[test]
fn two_visible_quotes_of_one_image_share_one_request() {
    let projection = FakeProjection::default()
        .row("$img", "mxc://src/img")
        .row("$far", "mxc://src/far")
        .quote("$reply1", "$img")
        .quote("$reply2", "$img")
        .quote("$offscreen", "$far");
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    // Only the demanded (visible) quoting slots are sent; the offscreen quote is not.
    h.replace(
        view,
        set(1, vec![quote("$reply1", 1), quote("$reply2", 2)]),
        &projection,
    )
    .unwrap();
    let started = h.started();
    assert_eq!(started.len(), 1, "one shared request");
    assert_eq!(started[0].1, thumb("mxc://src/img", 1));
    assert_eq!(h.ledger.consumers_of(&thumb("mxc://src/img", 1)), 2);
    assert_eq!(h.ledger.consumers_of(&thumb("mxc://src/far", 1)), 0);

    // Only one of the two demanded (the other beyond the cap): one consumer.
    h.replace(view, set(2, vec![quote("$reply1", 1)]), &projection)
        .unwrap();
    assert_eq!(h.ledger.consumers_of(&thumb("mxc://src/img", 1)), 1);
    assert!(
        h.started().is_empty(),
        "unchanged slot keeps its grant and job"
    );
}

// ---- Invariants 2/3: release on exit, shared release -------------------------

#[test]
fn shared_work_survives_exactly_while_a_consumer_remains() {
    let projection = FakeProjection::default()
        .row("$img", "mxc://src/img")
        .quote("$reply1", "$img")
        .quote("$reply2", "$img");
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(
        view,
        set(1, vec![quote("$reply1", 1), quote("$reply2", 2)]),
        &projection,
    )
    .unwrap();
    let (job, work) = h.started().remove(0);
    assert_eq!(
        h.ledger
            .complete_task(job, TaskOutcome::Published { bytes: MIB }),
        CompletionDisposition::Applied
    );
    // First reply leaves: the second still uses the shared thumbnail.
    h.replace(view, set(2, vec![quote("$reply2", 2)]), &projection)
        .unwrap();
    assert_eq!(
        h.ledger
            .slot_admission(view, &DemandSlotKey::new("$reply2", "quote")),
        Some(SlotAdmission::Ready { bytes: MIB })
    );
    assert!(h.ledger.take_effects().is_empty());
    // Last consumer leaves: the ready reference is withdrawn, no grant remains.
    h.replace(view, set(3, vec![]), &projection).unwrap();
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::WithdrawReady { work: work.clone() }]
    );
    assert_eq!(h.ledger.consumers_of(&work), 0);
    assert_eq!(h.ledger.stats().pinned_bytes, 0);
    assert!(!h.ledger.is_entry_pinned(&work));
}

// ---- Invariant 5 / matrix: A -> empty -> A before acknowledgement ------------

#[test]
fn exit_and_reentry_gets_a_fresh_grant_and_fences_the_old_job() {
    let projection = rows(1);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    let slot = DemandSlotKey::new("$row0", "image");
    h.replace(view, set(1, vec![image("$row0", 10)]), &projection)
        .unwrap();
    let (old_job, work) = h.started().remove(0);
    h.replace(view, set(2, vec![]), &projection).unwrap();
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::CancelTask { job: old_job }]
    );
    assert_eq!(h.ledger.stats().retiring_tasks, 1);
    h.replace(view, set(3, vec![image("$row0", 11)]), &projection)
        .unwrap();
    let (new_job, new_work) = h.started().remove(0);
    assert_ne!(new_job, old_job, "a re-added slot gets a new job");
    assert_eq!(new_work, work);
    assert_eq!(
        h.ledger.granted_attachment(view, &slot),
        Some(DemandAttachmentId(11))
    );
    // The old job's late success is fenced and restores nothing.
    assert_eq!(
        h.ledger
            .complete_task(old_job, TaskOutcome::Published { bytes: MIB }),
        CompletionDisposition::Fenced
    );
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::DiscardStaging { job: old_job }]
    );
    assert_eq!(
        h.ledger.slot_admission(view, &slot),
        Some(SlotAdmission::Running)
    );
    assert_eq!(h.ledger.stats().retiring_tasks, 0);
    assert_eq!(
        h.ledger
            .complete_task(new_job, TaskOutcome::Published { bytes: MIB }),
        CompletionDisposition::Applied
    );
    assert_eq!(
        h.ledger.slot_admission(view, &slot),
        Some(SlotAdmission::Ready { bytes: MIB })
    );
}

#[test]
fn late_success_and_late_failure_after_exit_are_fenced() {
    let projection = rows(2);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(view, set(1, images(0..2, 0)), &projection)
        .unwrap();
    let jobs = h.started();
    h.replace(view, set(2, vec![]), &projection).unwrap();
    assert_eq!(
        h.ledger
            .complete_task(jobs[0].0, TaskOutcome::Published { bytes: MIB }),
        CompletionDisposition::Fenced
    );
    assert_eq!(
        h.ledger.complete_task(jobs[1].0, TaskOutcome::Failed),
        CompletionDisposition::Fenced
    );
    let stats = h.ledger.stats();
    assert_eq!(
        (stats.works, stats.active_tasks, stats.retiring_tasks),
        (0, 0, 0)
    );
    assert_eq!(stats.pinned_bytes, 0);
    // A second completion for a settled job is fenced too.
    assert_eq!(
        h.ledger.complete_task(jobs[0].0, TaskOutcome::Failed),
        CompletionDisposition::Fenced
    );
}

#[test]
fn a_failed_slot_settles_without_retry_until_its_demand_changes() {
    let projection = rows(1);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    let slot = DemandSlotKey::new("$row0", "image");
    h.replace(view, set(1, vec![image("$row0", 1)]), &projection)
        .unwrap();
    let (job, _) = h.started().remove(0);
    h.ledger.complete_task(job, TaskOutcome::Failed);
    assert_eq!(
        h.ledger.slot_admission(view, &slot),
        Some(SlotAdmission::Failed)
    );
    // A further set with the same attachment does not retry.
    h.replace(view, set(2, vec![image("$row0", 1)]), &projection)
        .unwrap();
    assert!(h.started().is_empty());
    // A fresh attachment (re-entry) is a new demand.
    h.replace(view, set(3, vec![image("$row0", 2)]), &projection)
        .unwrap();
    assert_eq!(h.started().len(), 1);
}

// ---- Core demand rule 3: duplicate, reordered and conflicting sets ----------

#[test]
fn replacements_are_idempotent_ordered_and_conflict_safe() {
    let projection = rows(3);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(view, set(5, images(0..2, 0)), &projection)
        .unwrap();
    assert_eq!(h.started().len(), 2);
    // Replaying the identical revision (lost acknowledgement) is idempotent.
    h.replace(view, set(5, images(0..2, 0)), &projection)
        .unwrap();
    assert!(h.ledger.take_effects().is_empty());
    // A conflicting payload for the accepted revision fails and changes nothing.
    assert_eq!(
        h.replace(view, set(5, images(1..3, 0)), &projection),
        Err(DemandError::ConflictingRevision)
    );
    // An older (reordered) revision is rejected.
    assert_eq!(
        h.replace(view, set(4, vec![]), &projection),
        Err(DemandError::StaleRevision)
    );
    assert_eq!(h.ledger.view_grants(view), 2);
    assert!(h.ledger.take_effects().is_empty());
    // A set naming one slot twice is rejected without change.
    assert_eq!(
        h.replace(
            view,
            set(6, vec![image("$row0", 1), image("$row0", 2)]),
            &projection
        ),
        Err(DemandError::DuplicateSlot)
    );
    assert_eq!(h.ledger.view_grants(view), 2);
}

#[test]
fn stale_generations_are_rejected_and_a_generation_change_retires_views() {
    let projection = rows(1);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    let other = h.open(1, "side", "!other");
    h.replace(view, set(1, images(0..1, 0)), &projection)
        .unwrap();
    h.replace(other, set(1, images(0..1, 0)), &projection)
        .unwrap();
    let next = DemandGenerations {
        actor: 1,
        timeline: 2,
    };
    assert_eq!(
        h.ledger
            .replace(view, next, set(2, vec![]), &projection, h.now),
        Err(DemandError::StaleGeneration)
    );
    assert_eq!(h.ledger.generation_changed(&key("!room"), next), vec![view]);
    assert!(!h.ledger.is_view_live(view));
    assert_eq!(
        h.replace(view, set(3, vec![]), &projection),
        Err(DemandError::ViewRetired)
    );
    // The other key's view keeps its grant (shared work survives).
    assert_eq!(h.ledger.view_grants(other), 1);
    assert_eq!(h.ledger.consumers_of(&thumb("mxc://src/0", 1)), 1);
}

#[test]
fn unvalidated_entries_hold_no_grant_and_redaction_withdraws_on_the_next_set() {
    let mut projection = rows(2);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    let ack = h
        .ledger
        .replace(
            view,
            GEN,
            set(1, vec![image("$row0", 1), image("$unknown", 2)]),
            &projection,
            h.now,
        )
        .unwrap();
    assert_eq!(
        ack.unavailable,
        vec![DemandSlotKey::new("$unknown", "image")]
    );
    assert_eq!(h.ledger.view_grants(view), 1);
    let (job, work) = h.started().remove(0);
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });
    // Redaction: the renderer re-derives (new source revision) and Core rejects it.
    projection.redacted.insert("$row0".into());
    let mut redacted = image("$row0", 3);
    redacted.source_revision = 2;
    let ack = h
        .ledger
        .replace(view, GEN, set(2, vec![redacted]), &projection, h.now)
        .unwrap();
    assert_eq!(ack.unavailable, vec![DemandSlotKey::new("$row0", "image")]);
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::WithdrawReady { work }]
    );
    assert_eq!(h.ledger.stats().live_grants, 0);
}

// ---- Matrix: source replacement while visible and while hidden ---------------

#[test]
fn source_replacement_withdraws_the_old_version_and_demands_the_new_one() {
    let projection = rows(1);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(view, set(1, vec![image("$row0", 1)]), &projection)
        .unwrap();
    let (job, v1) = h.started().remove(0);
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });
    // Visible: same event, new source revision, fresh attachment.
    let mut edited = image("$row0", 2);
    edited.source_revision = 2;
    h.replace(view, set(2, vec![edited.clone()]), &projection)
        .unwrap();
    let effects = h.ledger.take_effects();
    assert!(effects.contains(&DemandEffect::WithdrawReady { work: v1.clone() }));
    let v2 = thumb("mxc://src/0", 2);
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, DemandEffect::StartTask { work, .. } if *work == v2))
    );
    // Hidden: leaves, is edited while hidden, comes back under the new version.
    h.replace(view, set(3, vec![]), &projection).unwrap();
    let mut edited_again = image("$row0", 3);
    edited_again.source_revision = 3;
    h.replace(view, set(4, vec![edited_again]), &projection)
        .unwrap();
    let started = h.started();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].1, thumb("mxc://src/0", 3));
    assert_eq!(h.ledger.consumers_of(&v1), 0);
    assert_eq!(h.ledger.consumers_of(&v2), 0);
}

#[test]
fn a_validated_cache_hit_satisfies_a_fresh_demand_without_a_task() {
    let mut projection = rows(1);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(view, set(1, vec![image("$row0", 1)]), &projection)
        .unwrap();
    let (job, work) = h.started().remove(0);
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: 2 * MIB });
    h.replace(view, set(2, vec![]), &projection).unwrap();
    // The executor published a validated cache entry; eviction may drop it, the
    // ledger no longer pins it.
    assert!(!h.ledger.is_entry_pinned(&work));
    projection.cache.insert(work.clone(), 2 * MIB);
    h.ledger.take_effects();
    h.replace(view, set(3, vec![image("$row0", 2)]), &projection)
        .unwrap();
    assert!(h.started().is_empty(), "cache hit, no task");
    assert_eq!(
        h.ledger
            .slot_admission(view, &DemandSlotKey::new("$row0", "image")),
        Some(SlotAdmission::Ready { bytes: 2 * MIB })
    );
    assert!(h.ledger.is_entry_pinned(&work));
    // After eviction (no cache entry), a fresh demand starts a task again.
    h.replace(view, set(4, vec![]), &projection).unwrap();
    projection.cache.clear();
    h.replace(view, set(5, vec![image("$row0", 3)]), &projection)
        .unwrap();
    assert_eq!(h.started().len(), 1);
}

// ---- Bounds: TIMELINE_DEMAND_VIEWS_MAX ---------------------------------------

#[test]
fn the_ninth_view_on_a_connection_is_refused_without_retiring_a_live_one() {
    let mut h = Harness::new();
    let views: Vec<_> = (0..TIMELINE_DEMAND_VIEWS_MAX)
        .map(|pane| h.open(1, &format!("pane{pane}"), "!room"))
        .collect();
    assert_eq!(
        h.ledger.open_view(
            DemandConnectionId(1),
            DemandPaneId("pane-extra".into()),
            key("!room"),
            GEN,
            h.now
        ),
        Err(DemandError::ViewCapacity)
    );
    assert!(views.iter().all(|view| h.ledger.is_view_live(*view)));
    // A replacement view on an existing pane supersedes it and fits.
    let replacement = h.open(1, "pane0", "!other");
    assert!(!h.ledger.is_view_live(views[0]));
    assert!(h.ledger.is_view_live(replacement));
    // Another connection has its own limit.
    h.open(2, "pane0", "!room");
    // After a close there is room again.
    assert!(h.ledger.close_view(views[1]));
    h.open(1, "pane-extra", "!room");
    assert_eq!(h.ledger.stats().live_views, TIMELINE_DEMAND_VIEWS_MAX + 1);
}

// ---- Bounds: TIMELINE_DEMAND_SET_ENTRIES_MAX, renderer rule 7 ----------------

#[test]
fn an_oversized_set_installs_the_empty_set_and_the_capped_set_restores_demand() {
    let count = TIMELINE_DEMAND_SET_ENTRIES_MAX + 1;
    let mut projection = rows(count);
    // Every row cached so grants are admitted without tasks.
    for index in 0..count {
        projection
            .cache
            .insert(thumb(&format!("mxc://src/{index}"), 1), 1024);
    }
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(
        view,
        set(1, images(0..TIMELINE_DEMAND_SET_ENTRIES_MAX, 0)),
        &projection,
    )
    .unwrap();
    assert_eq!(h.ledger.view_grants(view), TIMELINE_DEMAND_SET_ENTRIES_MAX);
    assert_eq!(
        h.replace(view, set(2, images(0..count, 1000)), &projection),
        Err(DemandError::DemandSetTooLarge)
    );
    let stats = h.ledger.stats();
    assert_eq!((stats.live_grants, stats.pinned_bytes), (0, 0));
    // Revision 2 was installed (empty): replaying it with the oversize payload conflicts.
    assert_eq!(
        h.replace(view, set(2, vec![]), &projection),
        Ok(()),
        "the empty set is the accepted revision 2"
    );
    h.replace(
        view,
        set(3, images(0..TIMELINE_DEMAND_SET_ENTRIES_MAX, 2000)),
        &projection,
    )
    .unwrap();
    assert_eq!(h.ledger.view_grants(view), TIMELINE_DEMAND_SET_ENTRIES_MAX);
}

// ---- Bounds: DISPLAY_TASKS_ACTIVE_MAX ----------------------------------------

#[test]
fn the_seventh_task_waits_deferred_until_a_place_frees() {
    let projection = rows(DISPLAY_TASKS_ACTIVE_MAX + 1);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(
        view,
        set(1, images(0..DISPLAY_TASKS_ACTIVE_MAX + 1, 0)),
        &projection,
    )
    .unwrap();
    let started = h.started();
    assert_eq!(started.len(), DISPLAY_TASKS_ACTIVE_MAX);
    let last = DemandSlotKey::new(format!("$row{DISPLAY_TASKS_ACTIVE_MAX}"), "image");
    assert_eq!(
        h.ledger.slot_admission(view, &last),
        Some(SlotAdmission::Deferred)
    );
    h.ledger
        .complete_task(started[0].0, TaskOutcome::Published { bytes: MIB });
    assert_eq!(h.started().len(), 1);
    assert_eq!(
        h.ledger.slot_admission(view, &last),
        Some(SlotAdmission::Running)
    );
}

// ---- Bounds: DISPLAY_TASKS_UNSETTLED_MAX, saturation and simultaneous exit ---

#[test]
fn retiring_work_never_exceeds_its_cap_and_release_never_waits() {
    let projection = rows(64);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    let other = h.open(1, "side", "!room");
    // Build up retiring work: start six, drop them, twice.
    h.replace(view, set(1, images(0..6, 0)), &projection)
        .unwrap();
    assert_eq!(h.started().len(), 6);
    h.replace(view, set(2, images(6..12, 0)), &projection)
        .unwrap();
    assert_eq!(h.started().len(), 6);
    assert_eq!(h.ledger.stats().retiring_tasks, 6);
    h.replace(view, set(3, images(12..24, 0)), &projection)
        .unwrap();
    // 12 retiring: only 4 places remain under the unsettled cap.
    let started = h.started();
    assert_eq!(started.len(), DISPLAY_TASKS_UNSETTLED_MAX - 12);
    let stats = h.ledger.stats();
    assert_eq!((stats.active_tasks, stats.retiring_tasks), (4, 12));
    assert_eq!(stats.deferred_works, 8);
    // Another view's demand waits behind the same counters.
    h.replace(other, set(1, images(40..42, 0)), &projection)
        .unwrap();
    assert!(h.started().is_empty());
    // Simultaneous exits (every slot of `view`) and a close of `other` in one
    // step: each is accepted at once, nothing waits for a retiring place.
    h.replace(view, set(4, vec![]), &projection).unwrap();
    assert!(h.ledger.close_view(other));
    let stats = h.ledger.stats();
    assert_eq!(stats.live_grants, 0);
    assert_eq!(stats.retiring_tasks, DISPLAY_TASKS_UNSETTLED_MAX);
    assert_eq!(stats.active_tasks, 0);
    assert!(stats.retiring_tasks <= DISPLAY_TASKS_UNSETTLED_MAX);
    // New demand is deferred while the cap is full and starts as work settles.
    h.replace(view, set(5, images(50..52, 0)), &projection)
        .unwrap();
    assert!(h.started().is_empty());
    h.ledger.complete_task(started[0].0, TaskOutcome::Failed);
    let next = h.started();
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].1, thumb("mxc://src/50", 1));
}

#[test]
fn deferred_work_starts_in_the_account_wide_order() {
    let projection = rows(32);
    let mut h = Harness::new();
    let older = h.open(1, "a", "!room");
    let newer = h.open(1, "b", "!room");
    // Saturate the active places with a third view.
    let filler = h.open(1, "c", "!room");
    h.replace(filler, set(1, images(0..6, 0)), &projection)
        .unwrap();
    let filler_jobs = h.started();
    h.replace(older, set(1, images(10..13, 0)), &projection)
        .unwrap();
    h.replace(newer, set(1, images(20..23, 0)), &projection)
        .unwrap();
    let interim = h
        .ledger
        .acquire_interim(thumb("mxc://src/30", 1), &projection);
    assert!(h.started().is_empty());
    // Closing the filler frees six active places in one step (its tasks
    // retire, holding unsettled places only); deferred demand starts at once.
    h.ledger.close_view(filler);
    let order: Vec<_> = h.started().into_iter().map(|(_, work)| work).collect();
    for (job, _) in &filler_jobs {
        assert_eq!(
            h.ledger.complete_task(*job, TaskOutcome::Failed),
            CompletionDisposition::Fenced
        );
    }
    // Newest accepted view first, one entry per view per pass, interim last in each pass.
    assert_eq!(
        order,
        vec![
            thumb("mxc://src/20", 1),
            thumb("mxc://src/10", 1),
            thumb("mxc://src/30", 1),
            thumb("mxc://src/21", 1),
            thumb("mxc://src/11", 1),
            thumb("mxc://src/22", 1),
        ]
    );
    assert_eq!(
        h.ledger.interim_admission(interim),
        Some(SlotAdmission::Running)
    );
}

#[test]
fn an_interim_consumer_release_drops_its_deferred_entry() {
    let projection = rows(8);
    let mut h = Harness::new();
    let ids: Vec<_> = (0..8)
        .map(|index| {
            h.ledger
                .acquire_interim(thumb(&format!("mxc://src/{index}"), 1), &projection)
        })
        .collect();
    assert_eq!(h.ledger.stats().deferred_works, 2);
    assert!(h.ledger.release_interim(ids[7]));
    assert!(h.ledger.release_interim(ids[6]));
    let stats = h.ledger.stats();
    assert_eq!((stats.deferred_works, stats.interim_consumers), (0, 6));
    assert!(stats.deferred_works <= stats.interim_consumers);
}

// ---- Bounds: DISPLAY_PREVIEW_ENTRY_MAX_BYTES ---------------------------------

#[test]
fn a_preview_larger_than_the_entry_cap_is_refused() {
    let mut projection = rows(3);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(view, set(1, images(0..2, 0)), &projection)
        .unwrap();
    let started = h.started();
    assert_eq!(
        h.ledger.complete_task(
            started[0].0,
            TaskOutcome::Published {
                bytes: DISPLAY_PREVIEW_ENTRY_MAX_BYTES
            }
        ),
        CompletionDisposition::Applied
    );
    assert_eq!(
        h.ledger.complete_task(
            started[1].0,
            TaskOutcome::Published {
                bytes: DISPLAY_PREVIEW_ENTRY_MAX_BYTES + 1
            }
        ),
        CompletionDisposition::Refused
    );
    assert_eq!(
        h.ledger
            .slot_admission(view, &DemandSlotKey::new("$row1", "image")),
        Some(SlotAdmission::Refused)
    );
    assert_eq!(
        h.ledger.stats().pinned_bytes,
        DISPLAY_PREVIEW_ENTRY_MAX_BYTES
    );
    // An oversized cache entry is refused rather than pinned.
    projection
        .cache
        .insert(thumb("mxc://src/2", 1), DISPLAY_PREVIEW_ENTRY_MAX_BYTES + 1);
    h.replace(view, set(2, images(0..3, 0)), &projection)
        .unwrap();
    assert_eq!(
        h.ledger
            .slot_admission(view, &DemandSlotKey::new("$row2", "image")),
        Some(SlotAdmission::Refused)
    );
}

// ---- Bounds: DISPLAY_PINNED_BYTES_MAX ----------------------------------------

#[test]
fn pinned_bytes_stop_at_the_cap_and_resume_when_a_pin_goes() {
    let fit = (DISPLAY_PINNED_BYTES_MAX / DISPLAY_PREVIEW_ENTRY_MAX_BYTES) as usize;
    let mut projection = rows(fit + 1);
    for index in 0..=fit {
        projection.cache.insert(
            thumb(&format!("mxc://src/{index}"), 1),
            DISPLAY_PREVIEW_ENTRY_MAX_BYTES,
        );
    }
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(view, set(1, images(0..fit + 1, 0)), &projection)
        .unwrap();
    assert_eq!(h.ledger.stats().pinned_bytes, DISPLAY_PINNED_BYTES_MAX);
    let last = DemandSlotKey::new(format!("$row{fit}"), "image");
    assert_eq!(
        h.ledger.slot_admission(view, &last),
        Some(SlotAdmission::Deferred)
    );
    assert!(
        h.started().is_empty(),
        "no task starts without headroom either"
    );
    h.replace(view, set(2, images(1..fit + 1, 0)), &projection)
        .unwrap();
    assert_eq!(
        h.ledger.slot_admission(view, &last),
        Some(SlotAdmission::Ready {
            bytes: DISPLAY_PREVIEW_ENTRY_MAX_BYTES
        })
    );
    assert_eq!(h.ledger.stats().pinned_bytes, DISPLAY_PINNED_BYTES_MAX);
}

// ---- Bounds: TIMELINE_DEMAND_VIEW_EXPIRY, lost close -------------------------

#[test]
fn a_view_with_a_lost_close_expires_and_a_late_close_is_harmless() {
    let projection = rows(2);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(view, set(1, images(0..1, 0)), &projection)
        .unwrap();
    let (job, _) = h.started().remove(0);
    let renewed = h.now;
    assert!(
        h.ledger
            .expire(renewed + TIMELINE_DEMAND_VIEW_EXPIRY - Duration::from_millis(1))
            .is_empty()
    );
    let expired = h.ledger.expire(renewed + TIMELINE_DEMAND_VIEW_EXPIRY);
    assert_eq!(expired, vec![view]);
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::CancelTask { job }]
    );
    // The renderer opens a fresh view on the same pane and sends a full set.
    h.now = renewed + TIMELINE_DEMAND_VIEW_EXPIRY;
    let fresh = h.open(1, "main", "!room");
    h.replace(fresh, set(1, images(1..2, 0)), &projection)
        .unwrap();
    let save = h
        .ledger
        .start_save(&key("!room"), "$row0", 1, &projection)
        .unwrap();
    // The lost close arrives late: it touches neither the fresh view nor the save.
    assert!(!h.ledger.close_view(view));
    assert_eq!(h.ledger.view_grants(fresh), 1);
    assert_eq!(h.ledger.handle_kind(save), Some(MediaHandleKind::Save));
    // A renewal keeps a view alive past the original deadline.
    let later = h.now + TIMELINE_DEMAND_VIEW_EXPIRY - Duration::from_secs(1);
    assert!(h.ledger.renew(fresh, later));
    assert!(
        h.ledger
            .expire(h.now + TIMELINE_DEMAND_VIEW_EXPIRY)
            .is_empty()
    );
    assert!(!h.ledger.renew(view, later));
}

// ---- Matrix: handoff, exit-wins, unavailable, save during close -------------

#[test]
fn an_open_from_a_live_row_pins_the_preview_and_survives_the_row_exit() {
    let projection = FakeProjection::default().row("$img", "mxc://src/img");
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    let slot = DemandSlotKey::new("$img", "image");
    h.replace(view, set(1, vec![image("$img", 1)]), &projection)
        .unwrap();
    let (job, preview) = h.started().remove(0);
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });
    let (handle, outcome) = h
        .ledger
        .open_from_row(
            &key("!room"),
            view,
            &slot,
            DemandAttachmentId(1),
            1,
            &projection,
        )
        .unwrap();
    assert_eq!(
        outcome,
        OpenOutcome::FromLiveGrant {
            preview_pinned: true
        }
    );
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::AcquireOriginal {
            handle,
            work: original("mxc://src/img", 1)
        }]
    );
    // The row scrolls out: no row grant, the viewer still pins the preview.
    h.replace(view, set(2, vec![]), &projection).unwrap();
    assert_eq!(h.ledger.stats().live_grants, 0);
    assert_eq!(
        h.ledger.stats().pinned_bytes,
        0,
        "handle pins are outside the display cap"
    );
    assert!(h.ledger.is_entry_pinned(&preview));
    // Closing the viewer releases it; a late acquisition is released on arrival.
    assert!(h.ledger.release_handle(handle));
    assert!(!h.ledger.is_entry_pinned(&preview));
    h.ledger.take_effects();
    assert!(
        !h.ledger
            .original_acquired(handle, original("mxc://src/img", 1))
    );
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::ReleaseLateAcquisition {
            handle,
            work: original("mxc://src/img", 1)
        }]
    );
}

#[test]
fn exit_wins_when_the_replacement_is_processed_first() {
    let mut projection = FakeProjection::default().row("$img", "mxc://src/img");
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    let slot = DemandSlotKey::new("$img", "image");
    h.replace(view, set(1, vec![image("$img", 1)]), &projection)
        .unwrap();
    h.replace(view, set(2, vec![]), &projection).unwrap();
    let (handle, outcome) = h
        .ledger
        .open_from_row(
            &key("!room"),
            view,
            &slot,
            DemandAttachmentId(1),
            1,
            &projection,
        )
        .unwrap();
    assert_eq!(outcome, OpenOutcome::Independent);
    assert_eq!(
        h.ledger.handle_original(handle),
        Some(&original("mxc://src/img", 1))
    );
    // Redacted: the open reports unavailable and creates no handle.
    projection.redacted.insert("$img".into());
    let before = h.ledger.stats().handles;
    assert_eq!(
        h.ledger.open_from_row(
            &key("!room"),
            view,
            &slot,
            DemandAttachmentId(1),
            1,
            &projection
        ),
        Err(MediaUnavailable)
    );
    assert_eq!(h.ledger.stats().handles, before);
}

#[test]
fn an_accepted_save_outlives_the_viewer_and_logout_ends_everything() {
    let projection = FakeProjection::default().row("$img", "mxc://src/img");
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(view, set(1, vec![image("$img", 1)]), &projection)
        .unwrap();
    let (viewer, _) = h
        .ledger
        .open_from_row(
            &key("!room"),
            view,
            &DemandSlotKey::new("$img", "image"),
            DemandAttachmentId(1),
            1,
            &projection,
        )
        .unwrap();
    let save = h
        .ledger
        .start_save(&key("!room"), "$img", 1, &projection)
        .unwrap();
    assert!(h.ledger.release_handle(viewer));
    assert_eq!(h.ledger.handle_kind(save), Some(MediaHandleKind::Save));
    assert!(
        h.ledger
            .original_acquired(save, original("mxc://src/img", 1))
    );
    h.ledger.session_ended();
    let stats = h.ledger.stats();
    assert_eq!(
        (
            stats.live_views,
            stats.live_grants,
            stats.handles,
            stats.works
        ),
        (0, 0, 0, 0)
    );
}

// ---- Matrix: concurrent panes, transport loss, remount -----------------------

#[test]
fn concurrent_panes_keep_their_grants_across_another_connections_loss() {
    let projection = rows(4);
    let mut h = Harness::new();
    let a = h.open(1, "main", "!room");
    let b = h.open(1, "side", "!room");
    let c = h.open(2, "main", "!other");
    h.replace(a, set(1, images(0..2, 0)), &projection).unwrap();
    h.replace(b, set(1, images(1..3, 0)), &projection).unwrap();
    h.replace(c, set(1, images(2..4, 0)), &projection).unwrap();
    assert_eq!(
        h.started().len(),
        4,
        "shared rows deduplicated across panes"
    );
    assert_eq!(h.ledger.consumers_of(&thumb("mxc://src/1", 1)), 2);
    assert_eq!(h.ledger.connection_lost(DemandConnectionId(2)), vec![c]);
    assert_eq!(h.ledger.consumers_of(&thumb("mxc://src/2", 1)), 1);
    assert_eq!(h.ledger.consumers_of(&thumb("mxc://src/3", 1)), 0);
    assert_eq!(
        h.ledger.take_effects().len(),
        1,
        "only the work no other pane needs is cancelled"
    );
    // Remount: a new view on the same pane supersedes `a`; its rows get fresh grants.
    let remounted = h.open(1, "main", "!room");
    assert!(!h.ledger.is_view_live(a));
    h.replace(remounted, set(1, images(0..2, 100)), &projection)
        .unwrap();
    assert_eq!(h.ledger.view_grants(remounted), 2);
    assert_eq!(h.ledger.view_grants(b), 2);
}

// ---- Matrix: paused writer across a source edit (ledger part) ----------------

#[test]
fn a_paused_writer_for_the_old_version_is_fenced_without_touching_the_save() {
    let projection = rows(1);
    let mut h = Harness::new();
    let view = h.open(1, "main", "!room");
    h.replace(view, set(1, vec![image("$row0", 1)]), &projection)
        .unwrap();
    let (old_writer, v1) = h.started().remove(0);
    let save = h
        .ledger
        .start_save(&key("!room"), "$row0", 1, &projection)
        .unwrap();
    // The source is edited; the visible slot demands version 2.
    let mut edited = image("$row0", 2);
    edited.source_revision = 2;
    h.replace(view, set(2, vec![edited]), &projection).unwrap();
    let (new_writer, v2) = h.started().remove(0);
    assert_ne!(v1, v2);
    assert_eq!(
        h.ledger
            .complete_task(new_writer, TaskOutcome::Published { bytes: MIB }),
        CompletionDisposition::Applied
    );
    // The old writer resumes: fenced, discards only its own staging.
    h.ledger.take_effects();
    assert_eq!(
        h.ledger
            .complete_task(old_writer, TaskOutcome::Published { bytes: MIB }),
        CompletionDisposition::Fenced
    );
    assert_eq!(
        h.ledger.take_effects(),
        vec![DemandEffect::DiscardStaging { job: old_writer }]
    );
    assert_eq!(
        h.ledger.handle_original(save),
        Some(&original("mxc://src/0", 1)),
        "the authorized save still reads the prior version"
    );
    assert!(h.ledger.is_entry_pinned(&v2));
    assert!(!h.ledger.is_entry_pinned(&v1));
}

// ---- Invariant 6: scroll independence ----------------------------------------

#[test]
fn scrolling_through_history_leaves_only_current_consumers() {
    for total in [100_usize, 1_000, 10_000] {
        let projection = rows(total);
        let mut h = Harness::new();
        let view = h.open(1, "main", "!room");
        let window = 12;
        let mut revision = 0;
        let mut attachment = 0;
        fn settle(h: &mut Harness) {
            // Every started task settles before the next checkpoint.
            loop {
                let effects = h.ledger.take_effects();
                let jobs: Vec<_> = effects
                    .iter()
                    .filter_map(|effect| match effect {
                        DemandEffect::StartTask { job, .. } | DemandEffect::CancelTask { job } => {
                            Some(*job)
                        }
                        _ => None,
                    })
                    .collect();
                if jobs.is_empty() {
                    break;
                }
                for job in jobs {
                    h.ledger
                        .complete_task(job, TaskOutcome::Published { bytes: 64 * 1024 });
                }
            }
        }
        let positions = (0..=total - window).step_by(window / 2).chain([0]);
        for top in positions {
            revision += 1;
            attachment += 1000;
            h.replace(
                view,
                set(revision, images(top..top + window, attachment)),
                &projection,
            )
            .unwrap();
            settle(&mut h);
            let stats = h.ledger.stats();
            assert!(stats.active_tasks <= DISPLAY_TASKS_ACTIVE_MAX);
            assert!(stats.active_tasks + stats.retiring_tasks <= DISPLAY_TASKS_UNSETTLED_MAX);
            assert!(stats.pinned_bytes <= DISPLAY_PINNED_BYTES_MAX);
        }
        let stats = h.ledger.stats();
        assert_eq!(stats.live_grants, window, "{total} rows");
        assert_eq!(stats.works, window, "{total} rows");
        assert_eq!(stats.active_tasks + stats.retiring_tasks, 0, "{total} rows");
        assert_eq!(
            stats.pinned_bytes,
            window as u64 * 64 * 1024,
            "{total} rows"
        );
        h.ledger.close_view(view);
        let stats = h.ledger.stats();
        assert_eq!(
            (stats.live_grants, stats.works, stats.pinned_bytes),
            (0, 0, 0)
        );
    }
}
