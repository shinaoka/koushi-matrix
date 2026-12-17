//! #2545 stage 3: headless proofs of the display-demand transitions, on fixed
//! inputs with a fake projection and cache (no network, Matrix or renderer).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use koushi_protocol::{AccountKey, TimelineKey};

use super::*;

#[derive(Default)]
struct FakeProjection {
    /// (row, source revision) → work; rows absent here are not members.
    members: HashMap<(String, u64), ResolvedWork>,
    cache: HashMap<WorkKey, u64>,
    authorized: HashSet<(String, u64)>,
}

#[derive(Clone, Default)]
struct FakeResolver(Arc<Mutex<FakeProjection>>);

impl DemandResolver for FakeResolver {
    fn resolve(&self, _timeline: &TimelineKey, entry: &DemandEntry) -> Option<ResolvedWork> {
        let state = self.0.lock().unwrap();
        state
            .members
            .get(&(entry.slot.row.clone(), entry.source_revision))
            .cloned()
    }

    fn validated_cache_size(&self, work: &WorkKey) -> Option<u64> {
        self.0.lock().unwrap().cache.get(work).copied()
    }

    fn authorize_original(&self, _t: &TimelineKey, slot: &SlotKey, source_revision: u64) -> bool {
        self.0
            .lock()
            .unwrap()
            .authorized
            .contains(&(slot.row.clone(), source_revision))
    }
}

impl FakeResolver {
    /// Registers `row` at revision 1 showing `source`'s preview.
    fn member(&self, row: &str, source: &str) -> WorkKey {
        self.member_at(row, 1, source, true)
    }

    fn member_at(&self, row: &str, revision: u64, source: &str, cancellable: bool) -> WorkKey {
        let work = work(source);
        let mut state = self.0.lock().unwrap();
        state.members.insert(
            (row.to_owned(), revision),
            ResolvedWork {
                work: work.clone(),
                cancellable,
            },
        );
        state.authorized.insert((row.to_owned(), revision));
        work
    }

    fn cache(&self, source: &str, bytes: u64) {
        self.0.lock().unwrap().cache.insert(work(source), bytes);
    }

    fn redact(&self, row: &str) {
        let mut state = self.0.lock().unwrap();
        state.members.retain(|(r, _), _| r != row);
        state.authorized.retain(|(r, _)| r != row);
    }
}

fn work(source: &str) -> WorkKey {
    WorkKey {
        source_version: source.to_owned(),
        rendition: "preview".to_owned(),
    }
}

fn timeline(room: &str) -> TimelineKey {
    TimelineKey::room(AccountKey("account".to_owned()), room)
}

fn slot(row: &str) -> SlotKey {
    SlotKey {
        row: row.to_owned(),
        slot: "media".to_owned(),
    }
}

fn entry(row: &str, attachment: u64) -> DemandEntry {
    entry_at(row, attachment, 1)
}

fn entry_at(row: &str, attachment: u64, source_revision: u64) -> DemandEntry {
    DemandEntry {
        slot: slot(row),
        attachment: AttachmentId(attachment),
        source_revision,
        purpose: DisplayPurpose::InlineMedia,
    }
}

const GENS: Generations = Generations {
    actor: 1,
    timeline: 1,
};
const CONN: ConnectionId = ConnectionId(1);

struct Harness {
    ledger: DisplayDemandLedger,
    resolver: FakeResolver,
    t0: Instant,
}

impl Harness {
    fn new() -> Self {
        let resolver = FakeResolver::default();
        Self {
            ledger: DisplayDemandLedger::new(Box::new(resolver.clone())),
            resolver,
            t0: Instant::now(),
        }
    }

    fn open(&mut self, pane: u64) -> ViewId {
        self.open_on(CONN, pane, "!room")
    }

    fn open_on(&mut self, connection: ConnectionId, pane: u64, room: &str) -> ViewId {
        let (view, effects) = self
            .ledger
            .open_view(connection, PaneId(pane), timeline(room), GENS, self.t0)
            .unwrap();
        assert!(effects.is_empty());
        view
    }

    fn replace(
        &mut self,
        view: ViewId,
        revision: u64,
        entries: Vec<DemandEntry>,
    ) -> Vec<DemandEffect> {
        self.ledger
            .replace_demand(view, GENS, revision, entries, self.t0)
            .unwrap()
            .effects
    }
}

fn started(effects: &[DemandEffect]) -> Vec<JobId> {
    effects
        .iter()
        .filter_map(|e| match e {
            DemandEffect::StartTask { job, .. } => Some(*job),
            _ => None,
        })
        .collect()
}

fn started_sources(effects: &[DemandEffect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            DemandEffect::StartTask { work, .. } => Some(work.source_version.clone()),
            _ => None,
        })
        .collect()
}

fn cancelled(effects: &[DemandEffect]) -> Vec<JobId> {
    effects
        .iter()
        .filter_map(|e| match e {
            DemandEffect::CancelTask { job } => Some(*job),
            _ => None,
        })
        .collect()
}

const MIB: u64 = 1024 * 1024;

// ---- visible-only demand and shared release (invariants 1-3) -------------

#[test]
fn two_visible_quotes_of_one_image_share_one_request_and_offscreen_quotes_request_nothing() {
    let mut h = Harness::new();
    let shared = h.resolver.member("reply-a", "mxc://image");
    h.resolver.member("reply-b", "mxc://image");
    // Offscreen quotes are members of the projection but never demanded.
    h.resolver.member("offscreen-1", "mxc://other-1");
    h.resolver.member("offscreen-2", "mxc://other-2");
    let view = h.open(1);

    let effects = h.replace(view, 1, vec![entry("reply-a", 1), entry("reply-b", 2)]);

    assert_eq!(started_sources(&effects), vec!["mxc://image"]);
    assert_eq!(h.ledger.consumers_of(&shared), 2);
    assert_eq!(h.ledger.consumers_of(&work("mxc://other-1")), 0);
    assert_eq!(h.ledger.stats().works, 1);
}

#[test]
fn first_reply_leaving_keeps_the_shared_thumbnail_for_the_second() {
    let mut h = Harness::new();
    let shared = h.resolver.member("reply-a", "mxc://image");
    h.resolver.member("reply-b", "mxc://image");
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry("reply-a", 1), entry("reply-b", 2)]))[0];
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });

    let effects = h.replace(view, 2, vec![entry("reply-b", 2)]);

    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(h.ledger.consumers_of(&shared), 1);
    assert_eq!(
        h.ledger.slot_state(view, &slot("reply-b")),
        Some(SlotDemandState::Ready { bytes: MIB })
    );
    assert!(h.ledger.is_entry_pinned(&shared));
}

#[test]
fn last_consumer_leaving_withdraws_the_ready_reference_and_unpins() {
    let mut h = Harness::new();
    let shared = h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry("row", 1)]))[0];
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });
    assert_eq!(h.ledger.stats().pinned_display_bytes, MIB);

    let effects = h.replace(view, 2, vec![]);

    assert_eq!(
        effects,
        vec![DemandEffect::WithdrawReady {
            work: shared.clone()
        }]
    );
    assert!(!h.ledger.is_entry_pinned(&shared));
    let stats = h.ledger.stats();
    assert_eq!(
        (stats.grants, stats.works, stats.pinned_display_bytes),
        (0, 0, 0)
    );
}

#[test]
fn non_member_entry_gets_no_grant_and_reports_unavailable() {
    let mut h = Harness::new();
    let view = h.open(1);
    let effects = h.replace(view, 1, vec![entry("not-in-projection", 1)]);
    assert!(effects.is_empty());
    assert_eq!(
        h.ledger.slot_state(view, &slot("not-in-projection")),
        Some(SlotDemandState::Unavailable)
    );
    assert_eq!(h.ledger.stats().grants, 0);
}

// ---- release, fencing and re-entry (invariant 5, matrix row 1) -----------

#[test]
fn exit_while_running_cancels_retires_and_fences_late_success() {
    let mut h = Harness::new();
    let image = h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry("row", 1)]))[0];

    let effects = h.replace(view, 2, vec![]);
    assert_eq!(cancelled(&effects), vec![job]);
    let stats = h.ledger.stats();
    assert_eq!((stats.active_tasks, stats.retiring_tasks), (0, 1));
    assert_eq!(stats.pinned_display_bytes, DISPLAY_PREVIEW_ENTRY_MAX_BYTES);

    let effects = h
        .ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });
    assert_eq!(effects, vec![DemandEffect::DiscardStaging { job }]);
    assert!(!h.ledger.is_entry_pinned(&image));
    assert_eq!(
        h.ledger.stats(),
        DemandStats {
            live_views: 1,
            ..DemandStats::default()
        }
    );
}

#[test]
fn late_failure_after_exit_changes_nothing() {
    let mut h = Harness::new();
    h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry("row", 1)]))[0];
    h.replace(view, 2, vec![]);
    let effects = h.ledger.complete_task(job, TaskOutcome::Failed);
    assert!(effects.is_empty());
    assert_eq!(h.ledger.stats().works, 0);
    // A duplicate completion for the same job is ignored.
    assert!(h.ledger.complete_task(job, TaskOutcome::Failed).is_empty());
}

#[test]
fn a_empty_a_before_acknowledgement_gets_a_fresh_job_and_the_old_completion_is_stale() {
    let mut h = Harness::new();
    let image = h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    let first = started(&h.replace(view, 1, vec![entry("row", 1)]))[0];
    h.replace(view, 2, vec![]);
    let effects = h.replace(view, 3, vec![entry("row", 2)]);
    let second = started(&effects)[0];
    assert_ne!(first, second);

    // The first job's late success does not satisfy the new attachment.
    let effects = h
        .ledger
        .complete_task(first, TaskOutcome::Published { bytes: MIB });
    assert_eq!(effects, vec![DemandEffect::DiscardStaging { job: first }]);
    assert_eq!(
        h.ledger.slot_state(view, &slot("row")),
        Some(SlotDemandState::Running)
    );

    h.ledger
        .complete_task(second, TaskOutcome::Published { bytes: MIB });
    assert_eq!(
        h.ledger.slot_state(view, &slot("row")),
        Some(SlotDemandState::Ready { bytes: MIB })
    );
    assert_eq!(h.ledger.consumers_of(&image), 1);
}

#[test]
fn unchanged_slot_keeps_its_grant_and_a_new_attachment_id_takes_a_fresh_one() {
    let mut h = Harness::new();
    h.resolver.member("row", "mxc://image");
    h.resolver.member("other", "mxc://other");
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry("row", 1)]))[0];

    // Same slot, attachment and source: no new work, task keeps running.
    let effects = h.replace(view, 2, vec![entry("row", 1), entry("other", 5)]);
    assert_eq!(started_sources(&effects), vec!["mxc://other"]);
    assert!(cancelled(&effects).is_empty());

    // A new attachment ID for the same slot ends the interval and takes a
    // fresh grant. Within one step the fresh grant is installed before the old
    // one is released, so the shared work it still needs keeps running (the
    // renderer fences delivery by attachment ID).
    let effects = h.replace(view, 3, vec![entry("row", 9), entry("other", 5)]);
    assert!(effects.is_empty(), "{effects:?}");
    assert_eq!(h.ledger.consumers_of(&work("mxc://image")), 1);
    assert_eq!(
        h.ledger.slot_state(view, &slot("row")),
        Some(SlotDemandState::Running)
    );

    // Across revisions (A, empty, A) the old job retires and a new one starts.
    assert_eq!(
        cancelled(&h.replace(view, 4, vec![entry("other", 5)])),
        vec![job]
    );
    let effects = h.replace(view, 5, vec![entry("row", 10), entry("other", 5)]);
    assert_eq!(started_sources(&effects), vec!["mxc://image"]);
    assert_ne!(started(&effects), vec![job]);
}

#[test]
fn removed_then_readded_slot_is_satisfied_by_a_validated_cache_hit() {
    let mut h = Harness::new();
    let image = h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry("row", 1)]))[0];
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });
    h.resolver.cache("mxc://image", MIB);
    h.replace(view, 2, vec![]);

    let effects = h.replace(view, 3, vec![entry("row", 2)]);
    assert_eq!(
        effects,
        vec![DemandEffect::PinCacheEntry {
            work: image,
            bytes: MIB
        }]
    );
    assert_eq!(h.ledger.stats().active_tasks, 0);
}

#[test]
fn remount_into_a_new_view_issues_a_fresh_demand() {
    let mut h = Harness::new();
    h.resolver.member("row", "mxc://image");
    let old = h.open(1);
    let first = started(&h.replace(old, 1, vec![entry("row", 1)]))[0];
    // Reopening the pane supersedes the old view (remount, new instance).
    let (new, effects) = h
        .ledger
        .open_view(CONN, PaneId(1), timeline("!room"), GENS, h.t0)
        .unwrap();
    assert_eq!(cancelled(&effects), vec![first]);
    assert!(!h.ledger.is_live(old));
    let second = started(&h.replace(new, 1, vec![entry("row", 1)]))[0];
    assert_ne!(first, second);
    assert!(
        h.ledger
            .complete_task(first, TaskOutcome::Published { bytes: 1 })
            .contains(&DemandEffect::DiscardStaging { job: first })
    );
}

// ---- revision protocol (Core demand rules 3 and 5) -----------------------

#[test]
fn identical_replay_is_idempotent_and_conflicts_stale_revisions_and_generations_fail_unchanged() {
    let mut h = Harness::new();
    h.resolver.member("a", "mxc://a");
    h.resolver.member("b", "mxc://b");
    let view = h.open(1);
    let effects = h.replace(view, 5, vec![entry("a", 1)]);
    assert_eq!(started(&effects).len(), 1);

    // Lost acknowledgement: the same revision replays without effects.
    assert!(h.replace(view, 5, vec![entry("a", 1)]).is_empty());

    let conflict = h
        .ledger
        .replace_demand(view, GENS, 5, vec![entry("b", 1)], h.t0);
    assert_eq!(
        conflict.unwrap_err().error,
        ReplaceDemandError::ConflictingRevision
    );
    let stale = h.ledger.replace_demand(view, GENS, 4, vec![], h.t0);
    assert_eq!(stale.unwrap_err().error, ReplaceDemandError::StaleRevision);
    let other_gen = Generations {
        actor: 1,
        timeline: 2,
    };
    let stale_gen = h.ledger.replace_demand(view, other_gen, 6, vec![], h.t0);
    assert_eq!(
        stale_gen.unwrap_err().error,
        ReplaceDemandError::StaleGeneration
    );
    let dup = h
        .ledger
        .replace_demand(view, GENS, 6, vec![entry("a", 1), entry("a", 2)], h.t0);
    assert_eq!(dup.unwrap_err().error, ReplaceDemandError::DuplicateSlot);

    // None of the failures changed the accepted set.
    assert_eq!(h.ledger.view_grants(view), 1);
    assert_eq!(
        h.ledger.slot_state(view, &slot("a")),
        Some(SlotDemandState::Running)
    );
    assert_eq!(h.ledger.slot_state(view, &slot("b")), None);
}

#[test]
fn reordered_older_revision_after_a_newer_one_is_rejected() {
    let mut h = Harness::new();
    h.resolver.member("a", "mxc://a");
    h.resolver.member("b", "mxc://b");
    let view = h.open(1);
    h.replace(view, 2, vec![entry("b", 2)]);
    let late = h
        .ledger
        .replace_demand(view, GENS, 1, vec![entry("a", 1)], h.t0);
    assert_eq!(late.unwrap_err().error, ReplaceDemandError::StaleRevision);
    assert_eq!(h.ledger.consumers_of(&work("mxc://a")), 0);
}

// ---- source replacement and redaction (matrix row 3) ---------------------

#[test]
fn source_replaced_while_visible_releases_the_old_version_and_demands_the_new() {
    let mut h = Harness::new();
    let old = h.resolver.member_at("row", 1, "mxc://v1", true);
    let new = h.resolver.member_at("row", 2, "mxc://v2", true);
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry_at("row", 1, 1)]))[0];
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });

    let effects = h.replace(view, 2, vec![entry_at("row", 2, 2)]);
    assert!(effects.contains(&DemandEffect::StartTask {
        job: JobId(2),
        work: new.clone(),
        cancellable: true
    }));
    assert!(effects.contains(&DemandEffect::WithdrawReady { work: old.clone() }));
    assert!(!h.ledger.is_entry_pinned(&old));
}

#[test]
fn source_replaced_while_hidden_is_demanded_afresh_on_return() {
    let mut h = Harness::new();
    h.resolver.member_at("row", 1, "mxc://v1", true);
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry_at("row", 1, 1)]))[0];
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });
    h.replace(view, 2, vec![]);
    // Edited while hidden: only revision 2 is a member now.
    h.resolver.redact("row");
    h.resolver.member_at("row", 2, "mxc://v2", true);
    let stale = h.replace(view, 3, vec![entry_at("row", 3, 1)]);
    assert!(stale.is_empty());
    assert_eq!(
        h.ledger.slot_state(view, &slot("row")),
        Some(SlotDemandState::Unavailable)
    );
    let fresh = h.replace(view, 4, vec![entry_at("row", 4, 2)]);
    assert_eq!(started_sources(&fresh), vec!["mxc://v2"]);
}

#[test]
fn redacted_event_cannot_be_opened_after_exit() {
    let mut h = Harness::new();
    h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    h.replace(view, 1, vec![entry("row", 1)]);
    h.replace(view, 2, vec![]);
    h.resolver.redact("row");
    let open = h
        .ledger
        .open_from_row(view, &slot("row"), AttachmentId(1), 1, &timeline("!room"));
    assert_eq!(open, Err(OpenHandleError::Unavailable));
    assert_eq!(h.ledger.stats().handles, 0);
}

// ---- handoff (matrix row 4) -----------------------------------------------

#[test]
fn open_from_visible_row_pins_the_preview_and_survives_the_row_scrolling_out() {
    let mut h = Harness::new();
    let image = h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry("row", 1)]))[0];
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });

    // The open precedes the replacement that removes the slot on the channel.
    let handle = h
        .ledger
        .open_from_row(view, &slot("row"), AttachmentId(1), 1, &timeline("!room"))
        .unwrap();
    let effects = h.replace(view, 2, vec![]);
    assert_eq!(
        effects,
        vec![DemandEffect::WithdrawReady {
            work: image.clone()
        }]
    );
    assert_eq!(h.ledger.stats().grants, 0, "the row holds no grant");
    assert!(h.ledger.is_entry_pinned(&image), "the viewer keeps access");
    assert_eq!(
        h.ledger.stats().pinned_display_bytes,
        0,
        "handle pins are outside the cap"
    );

    assert_eq!(
        h.ledger.handle_acquired(handle),
        HandleAcquisition::Delivered
    );
    h.ledger.release_handle(handle);
    assert!(!h.ledger.is_entry_pinned(&image));
    assert_eq!(h.ledger.stats().handle_pinned_entries, 0);
}

#[test]
fn exit_wins_when_the_replacement_is_processed_before_the_open() {
    let mut h = Harness::new();
    let image = h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry("row", 1)]))[0];
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });
    h.replace(view, 2, vec![]);

    let handle = h
        .ledger
        .open_from_row(view, &slot("row"), AttachmentId(1), 1, &timeline("!room"))
        .unwrap();
    assert!(
        !h.ledger.is_entry_pinned(&image),
        "no preview pin once exit won"
    );
    assert_eq!(h.ledger.stats().handles, 1);
    h.ledger.release_handle(handle);
}

#[test]
fn late_acquisition_after_viewer_close_is_released_on_arrival_and_a_save_outlives_the_view() {
    let mut h = Harness::new();
    h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    h.replace(view, 1, vec![entry("row", 1)]);
    let viewer = h
        .ledger
        .open_from_row(view, &slot("row"), AttachmentId(1), 1, &timeline("!room"))
        .unwrap();
    let save = h
        .ledger
        .open_explicit(&timeline("!room"), &slot("row"), 1)
        .unwrap();

    h.ledger.release_handle(viewer);
    h.ledger.close_view(view);
    assert_eq!(
        h.ledger.handle_acquired(viewer),
        HandleAcquisition::ReleasedOnArrival
    );
    assert_eq!(h.ledger.handle_acquired(save), HandleAcquisition::Delivered);
    assert_eq!(h.ledger.stats().handles, 1);
    h.ledger.release_handle(save);
    // The closed view's running task retires and settles on its own.
    assert_eq!(h.ledger.stats().retiring_tasks, 1);
    h.ledger
        .complete_task(JobId(1), TaskOutcome::Published { bytes: 1 });
    assert_eq!(h.ledger.stats(), DemandStats::default());
}

// ---- view lifetime (matrix rows 5 and 6) ----------------------------------

#[test]
fn lost_close_expires_at_the_boundary_and_a_late_close_spares_the_replacement_view() {
    let mut h = Harness::new();
    h.resolver.member("row", "mxc://image");
    let old = h.open(1);
    let job = started(&h.replace(old, 1, vec![entry("row", 1)]))[0];
    h.ledger
        .complete_task(job, TaskOutcome::Published { bytes: MIB });
    let save = h
        .ledger
        .open_explicit(&timeline("!room"), &slot("row"), 1)
        .unwrap();

    let just_before = h.t0 + TIMELINE_DEMAND_VIEW_EXPIRY - Duration::from_millis(1);
    assert!(h.ledger.expire_idle(just_before).is_empty());
    assert!(h.ledger.is_live(old));
    let effects = h.ledger.expire_idle(h.t0 + TIMELINE_DEMAND_VIEW_EXPIRY);
    assert_eq!(
        effects,
        vec![DemandEffect::WithdrawReady {
            work: work("mxc://image")
        }]
    );
    assert!(!h.ledger.is_live(old));

    // The renderer opens a fresh view and sends a full set; then the old
    // view's close arrives late.
    let fresh = h.open(1);
    h.replace(fresh, 1, vec![entry("row", 2)]);
    assert!(h.ledger.close_view(old).is_empty());
    assert!(h.ledger.is_live(fresh));
    assert_eq!(h.ledger.view_grants(fresh), 1);
    assert_eq!(h.ledger.handle_acquired(save), HandleAcquisition::Delivered);
    let retired = h.ledger.replace_demand(old, GENS, 2, vec![], h.t0);
    assert_eq!(retired.unwrap_err().error, ReplaceDemandError::ViewRetired);
}

#[test]
fn renewal_keeps_a_view_alive_past_the_original_deadline() {
    let mut h = Harness::new();
    let view = h.open(1);
    assert!(h.ledger.renew(view, h.t0 + Duration::from_secs(30)));
    assert!(
        h.ledger
            .expire_idle(h.t0 + Duration::from_secs(60))
            .is_empty()
    );
    assert!(h.ledger.is_live(view));
    h.ledger.expire_idle(h.t0 + Duration::from_secs(90));
    assert!(!h.ledger.is_live(view));
    assert!(!h.ledger.renew(view, h.t0 + Duration::from_secs(91)));
}

#[test]
fn concurrent_panes_share_work_and_connection_loss_spares_other_connections() {
    let mut h = Harness::new();
    let image = h.resolver.member("row", "mxc://image");
    h.resolver.member("elsewhere", "mxc://elsewhere");
    let same_a = h.open_on(CONN, 1, "!room");
    let same_b = h.open_on(CONN, 2, "!room");
    let other = h.open_on(ConnectionId(2), 1, "!other");
    let effects = h.replace(same_a, 1, vec![entry("row", 1)]);
    assert_eq!(started(&effects).len(), 1);
    assert!(h.replace(same_b, 1, vec![entry("row", 1)]).is_empty());
    h.replace(other, 1, vec![entry("row", 7), entry("elsewhere", 8)]);
    assert_eq!(h.ledger.consumers_of(&image), 3);

    h.ledger.close_view(same_a);
    assert_eq!(h.ledger.consumers_of(&image), 2);
    let effects = h.ledger.connection_lost(CONN);
    assert!(
        cancelled(&effects).is_empty(),
        "the other connection still needs it"
    );
    assert!(!h.ledger.is_live(same_b));
    assert!(h.ledger.is_live(other));
    assert_eq!(h.ledger.view_grants(other), 2);
    assert_eq!(h.ledger.consumers_of(&image), 1);
}

#[test]
fn generation_change_retires_only_that_timelines_old_views() {
    let mut h = Harness::new();
    h.resolver.member("row", "mxc://image");
    let room = h.open_on(CONN, 1, "!room");
    let other = h.open_on(CONN, 2, "!other");
    h.replace(room, 1, vec![entry("row", 1)]);
    h.replace(other, 1, vec![entry("row", 2)]);
    h.ledger.generation_changed(
        &timeline("!room"),
        Generations {
            actor: 1,
            timeline: 2,
        },
    );
    assert!(!h.ledger.is_live(room));
    assert!(h.ledger.is_live(other));
    assert_eq!(h.ledger.consumers_of(&work("mxc://image")), 1);
}

#[test]
fn logout_releases_every_owner() {
    let mut h = Harness::new();
    h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    let job = started(&h.replace(view, 1, vec![entry("row", 1)]))[0];
    h.ledger.acquire_interim(
        InterimConsumerId(1),
        ResolvedWork {
            work: work("mxc://avatar"),
            cancellable: true,
        },
    );
    h.ledger
        .open_explicit(&timeline("!room"), &slot("row"), 1)
        .unwrap();

    let effects = h.ledger.logout();
    assert!(cancelled(&effects).contains(&job));
    let stats = h.ledger.stats();
    assert_eq!(
        (
            stats.live_views,
            stats.grants,
            stats.works,
            stats.handles,
            stats.interim_consumers
        ),
        (0, 0, 0, 0, 0)
    );
    assert_eq!(stats.active_tasks, 0);
    for job in [JobId(1), JobId(2)] {
        h.ledger.complete_task(job, TaskOutcome::Failed);
    }
    assert_eq!(h.ledger.stats(), DemandStats::default());
}

// ---- interim paths ----------------------------------------------------------

#[test]
fn interim_consumer_shares_work_with_a_grant_and_its_deferred_entry_goes_with_it() {
    let mut h = Harness::new();
    let image = h.resolver.member("row", "mxc://image");
    let view = h.open(1);
    h.replace(view, 1, vec![entry("row", 1)]);
    let effects = h.ledger.acquire_interim(
        InterimConsumerId(1),
        ResolvedWork {
            work: image.clone(),
            cancellable: true,
        },
    );
    assert!(effects.is_empty(), "joins the running task");
    assert_eq!(h.ledger.consumers_of(&image), 2);
    assert!(cancelled(&h.replace(view, 2, vec![])).is_empty());
    assert_eq!(
        cancelled(&h.ledger.release_interim(InterimConsumerId(1))).len(),
        1
    );

    // Deferred interim demand is removed when its consumer releases.
    for index in 0..DISPLAY_TASKS_ACTIVE_MAX {
        h.ledger.acquire_interim(
            InterimConsumerId(10 + index as u64),
            ResolvedWork {
                work: work(&format!("mxc://busy-{index}")),
                cancellable: true,
            },
        );
    }
    let waiting = InterimConsumerId(99);
    h.ledger.acquire_interim(
        waiting,
        ResolvedWork {
            work: work("mxc://waiting"),
            cancellable: true,
        },
    );
    assert_eq!(
        h.ledger.interim_state(waiting),
        Some(SlotDemandState::Deferred)
    );
    h.ledger.release_interim(waiting);
    assert_eq!(h.ledger.stats().deferred_works, 0);
}

// ---- limits at their boundary (invariant 10) -------------------------------

#[test]
fn views_max_admits_the_eighth_view_and_refuses_the_ninth_without_retiring_any() {
    let mut h = Harness::new();
    let views: Vec<ViewId> = (0..TIMELINE_DEMAND_VIEWS_MAX as u64)
        .map(|p| h.open(p))
        .collect();
    let ninth = h
        .ledger
        .open_view(CONN, PaneId(100), timeline("!room"), GENS, h.t0);
    assert_eq!(ninth.unwrap_err(), OpenViewError::Capacity);
    assert!(views.iter().all(|view| h.ledger.is_live(*view)));
    // Another connection has its own limit, and reopening a pane supersedes.
    h.open_on(ConnectionId(2), 0, "!room");
    let reopened = h.open(0);
    assert!(!h.ledger.is_live(views[0]));
    assert!(h.ledger.is_live(reopened));
    // Retiring one of its own views lets the renderer retry the open.
    h.ledger.close_view(views[1]);
    h.open(100);
}

#[test]
fn set_entries_max_accepts_256_and_an_oversized_set_empties_the_view_until_a_capped_set() {
    let mut h = Harness::new();
    let rows: Vec<String> = (0..=TIMELINE_DEMAND_SET_ENTRIES_MAX)
        .map(|i| format!("row-{i}"))
        .collect();
    for row in &rows {
        h.resolver.member(row, &format!("mxc://{row}"));
        h.resolver.cache(&format!("mxc://{row}"), 1024);
    }
    let view = h.open(1);
    let capped: Vec<DemandEntry> = rows[..TIMELINE_DEMAND_SET_ENTRIES_MAX]
        .iter()
        .enumerate()
        .map(|(i, row)| entry(row, i as u64))
        .collect();
    h.replace(view, 1, capped.clone());
    assert_eq!(h.ledger.view_grants(view), TIMELINE_DEMAND_SET_ENTRIES_MAX);

    let oversized: Vec<DemandEntry> = rows
        .iter()
        .enumerate()
        .map(|(i, row)| entry(row, 1000 + i as u64))
        .collect();
    let rejection = h
        .ledger
        .replace_demand(view, GENS, 2, oversized.clone(), h.t0)
        .unwrap_err();
    assert_eq!(rejection.error, ReplaceDemandError::DemandSetTooLarge);
    assert_eq!(
        rejection.effects.len(),
        TIMELINE_DEMAND_SET_ENTRIES_MAX,
        "every pin withdrawn"
    );
    assert_eq!(h.ledger.view_grants(view), 0);
    assert_eq!(h.ledger.stats().pinned_display_bytes, 0);
    // Replaying the oversized revision fails the same way and changes nothing.
    let replay = h
        .ledger
        .replace_demand(view, GENS, 2, oversized, h.t0)
        .unwrap_err();
    assert_eq!(
        replay,
        DemandRejection::from(ReplaceDemandError::DemandSetTooLarge)
    );

    // The renderer's capped set under fresh attachment IDs restores demand.
    let restored: Vec<DemandEntry> = rows[..TIMELINE_DEMAND_SET_ENTRIES_MAX]
        .iter()
        .enumerate()
        .map(|(i, row)| entry(row, 5000 + i as u64))
        .collect();
    h.replace(view, 3, restored);
    assert_eq!(h.ledger.view_grants(view), TIMELINE_DEMAND_SET_ENTRIES_MAX);
    assert_eq!(h.ledger.slot_state(view, &slot("row-256")), None);
}

#[test]
fn active_max_starts_the_sixth_task_and_defers_the_seventh_until_one_settles() {
    let mut h = Harness::new();
    let rows: Vec<String> = (0..=DISPLAY_TASKS_ACTIVE_MAX)
        .map(|i| format!("row-{i}"))
        .collect();
    for row in &rows {
        h.resolver.member(row, &format!("mxc://{row}"));
    }
    let view = h.open(1);
    let entries = rows
        .iter()
        .enumerate()
        .map(|(i, r)| entry(r, i as u64))
        .collect();
    let jobs = started(&h.replace(view, 1, entries));
    assert_eq!(jobs.len(), DISPLAY_TASKS_ACTIVE_MAX);
    assert_eq!(
        h.ledger.slot_state(view, &slot("row-6")),
        Some(SlotDemandState::Deferred)
    );

    let effects = h
        .ledger
        .complete_task(jobs[0], TaskOutcome::Published { bytes: 10 });
    assert_eq!(started_sources(&effects), vec!["mxc://row-6"]);
}

#[test]
fn unsettled_max_bounds_retiring_work_under_simultaneous_exits_and_a_close() {
    let mut h = Harness::new();
    for i in 0..40 {
        // Odd rows are non-cancellable operations.
        h.resolver.member_at(
            &format!("row-{i}"),
            1,
            &format!("mxc://row-{i}"),
            i % 2 == 0,
        );
    }
    let rows = |range: std::ops::Range<usize>| -> Vec<DemandEntry> {
        range
            .map(|i| entry(&format!("row-{i}"), i as u64))
            .collect()
    };
    let a = h.open(1);
    let b = h.open(2);

    // Pane A saturates the active counter.
    let first = started(&h.replace(a, 1, rows(0..6)));
    assert_eq!(first.len(), 6);
    // Exits move them to retiring without waiting; only cancellable ones are signalled.
    let effects = h.replace(a, 2, rows(6..12));
    assert_eq!(cancelled(&effects).len(), 3);
    assert_eq!(started(&effects).len(), 6);
    let stats = h.ledger.stats();
    assert_eq!((stats.active_tasks, stats.retiring_tasks), (6, 6));

    // Pane B demands more while A's tasks run: only 4 unsettled places remain,
    // but B's set is still installed and acknowledged.
    let effects = h.replace(b, 1, rows(20..26));
    assert!(started(&effects).is_empty(), "active is saturated");
    assert_eq!(h.ledger.view_grants(b), 6);

    // Simultaneous exits of every A slot and a close of B in one step.
    let exits = h.replace(a, 3, vec![]);
    assert!(started(&exits).len() <= 4);
    let close = h.ledger.close_view(b);
    let stats = h.ledger.stats();
    assert!(stats.active_tasks + stats.retiring_tasks <= DISPLAY_TASKS_UNSETTLED_MAX);
    assert_eq!(stats.active_tasks, 0, "{stats:?} {close:?}");
    assert_eq!(stats.grants, 0);
    assert_eq!(stats.retiring_tasks, DISPLAY_TASKS_UNSETTLED_MAX);

    // A fresh view is acknowledged at once but starts nothing until places free.
    let c = h.open(3);
    let effects = h.replace(c, 1, rows(30..33));
    assert!(started(&effects).is_empty());
    assert_eq!(h.ledger.view_grants(c), 3);
    // Each settlement frees one place; deferred demand starts in entry order.
    let effects = h.ledger.complete_task(first[0], TaskOutcome::Failed);
    assert_eq!(started_sources(&effects), vec!["mxc://row-30"]);
    let effects = h
        .ledger
        .complete_task(first[1], TaskOutcome::Published { bytes: 1 });
    assert_eq!(started_sources(&effects), vec!["mxc://row-31"]);
    assert!(effects.contains(&DemandEffect::DiscardStaging { job: first[1] }));
}

#[test]
fn account_wide_order_is_latest_view_first_one_entry_per_view_per_pass_then_interim() {
    let mut h = Harness::new();
    for name in ["a1", "a2", "b1", "b2"] {
        h.resolver.member(name, &format!("mxc://{name}"));
    }
    // Fill the pinned-byte budget with cache hits of a separate view so nothing
    // can start, then free it in one step.
    for i in 0..64 {
        let name = format!("hit-{i}");
        h.resolver.member(&name, &format!("mxc://{name}"));
        h.resolver
            .cache(&format!("mxc://{name}"), DISPLAY_PREVIEW_ENTRY_MAX_BYTES);
    }
    let hits = h.open(9);
    h.replace(
        hits,
        1,
        (0..64).map(|i| entry(&format!("hit-{i}"), i)).collect(),
    );
    assert_eq!(
        h.ledger.stats().pinned_display_bytes,
        DISPLAY_PINNED_BYTES_MAX
    );

    let a = h.open(1);
    let b = h.open(2);
    h.replace(a, 1, vec![entry("a1", 1), entry("a2", 2)]);
    h.replace(b, 1, vec![entry("b1", 1), entry("b2", 2)]);
    h.ledger.acquire_interim(
        InterimConsumerId(1),
        ResolvedWork {
            work: work("mxc://interim"),
            cancellable: true,
        },
    );
    assert_eq!(h.ledger.stats().active_tasks, 0);

    let effects = h.ledger.close_view(hits);
    // B accepted last, so it goes first; one entry per view per pass; the
    // interim queue takes its turn after the views in each pass.
    assert_eq!(
        started_sources(&effects),
        vec![
            "mxc://b1",
            "mxc://a1",
            "mxc://interim",
            "mxc://b2",
            "mxc://a2"
        ]
    );
}

#[test]
fn pinned_bytes_max_admits_the_hit_that_reaches_it_and_defers_the_next() {
    let mut h = Harness::new();
    let count = (DISPLAY_PINNED_BYTES_MAX / DISPLAY_PREVIEW_ENTRY_MAX_BYTES) as usize;
    for i in 0..=count {
        let name = format!("hit-{i}");
        h.resolver.member(&name, &format!("mxc://{name}"));
        h.resolver
            .cache(&format!("mxc://{name}"), DISPLAY_PREVIEW_ENTRY_MAX_BYTES);
    }
    let view = h.open(1);
    let entries: Vec<DemandEntry> = (0..=count)
        .map(|i| entry(&format!("hit-{i}"), i as u64))
        .collect();
    h.replace(view, 1, entries[..count].to_vec());
    assert_eq!(
        h.ledger.stats().pinned_display_bytes,
        DISPLAY_PINNED_BYTES_MAX
    );

    h.replace(view, 2, entries.clone());
    let last = slot(&format!("hit-{count}"));
    assert_eq!(
        h.ledger.slot_state(view, &last),
        Some(SlotDemandState::Deferred)
    );
    assert_eq!(
        h.ledger.stats().pinned_display_bytes,
        DISPLAY_PINNED_BYTES_MAX
    );

    // One pin goes; the deferred hit takes its place.
    let effects = h.replace(view, 3, entries[1..].to_vec());
    assert!(effects.contains(&DemandEffect::PinCacheEntry {
        work: work(&format!("mxc://hit-{count}")),
        bytes: DISPLAY_PREVIEW_ENTRY_MAX_BYTES,
    }));
    assert_eq!(
        h.ledger.stats().pinned_display_bytes,
        DISPLAY_PINNED_BYTES_MAX
    );
}

#[test]
fn preview_entry_max_accepts_exactly_4_mib_and_refuses_one_byte_more() {
    let mut h = Harness::new();
    h.resolver.member("fits", "mxc://fits");
    h.resolver.member("big", "mxc://big");
    h.resolver.member("cached-big", "mxc://cached-big");
    h.resolver
        .cache("mxc://cached-big", DISPLAY_PREVIEW_ENTRY_MAX_BYTES + 1);
    let view = h.open(1);
    let jobs = started(&h.replace(
        view,
        1,
        vec![entry("fits", 1), entry("big", 2), entry("cached-big", 3)],
    ));
    assert_eq!(
        h.ledger.slot_state(view, &slot("cached-big")),
        Some(SlotDemandState::Refused)
    );

    h.ledger.complete_task(
        jobs[0],
        TaskOutcome::Published {
            bytes: DISPLAY_PREVIEW_ENTRY_MAX_BYTES,
        },
    );
    let effects = h.ledger.complete_task(
        jobs[1],
        TaskOutcome::Published {
            bytes: DISPLAY_PREVIEW_ENTRY_MAX_BYTES + 1,
        },
    );
    assert_eq!(effects, vec![DemandEffect::DiscardStaging { job: jobs[1] }]);
    assert_eq!(
        h.ledger.slot_state(view, &slot("fits")),
        Some(SlotDemandState::Ready {
            bytes: DISPLAY_PREVIEW_ENTRY_MAX_BYTES
        })
    );
    assert_eq!(
        h.ledger.slot_state(view, &slot("big")),
        Some(SlotDemandState::Refused)
    );
    assert_eq!(
        h.ledger.stats().pinned_display_bytes,
        DISPLAY_PREVIEW_ENTRY_MAX_BYTES
    );
}

#[test]
fn named_limits_match_the_state_machine_contract() {
    assert_eq!(TIMELINE_DEMAND_VIEWS_MAX, 8);
    assert_eq!(TIMELINE_DEMAND_SET_ENTRIES_MAX, 256);
    assert_eq!(DISPLAY_TASKS_ACTIVE_MAX, 6);
    assert_eq!(DISPLAY_TASKS_UNSETTLED_MAX, 16);
    assert_eq!(DISPLAY_PREVIEW_ENTRY_MAX_BYTES, 4 * MIB);
    assert_eq!(DISPLAY_PINNED_BYTES_MAX, 256 * MIB);
    assert_eq!(TIMELINE_DEMAND_VIEW_EXPIRY, Duration::from_secs(60));
}

// ---- scroll independence (invariant 6) -------------------------------------

fn scroll_through(rows: usize) -> DemandStats {
    let mut h = Harness::new();
    const WINDOW: usize = 20;
    for i in 0..rows {
        h.resolver
            .member(&format!("row-{i}"), &format!("mxc://row-{i}"));
    }
    let view = h.open(1);
    let mut attachment = 0;
    let mut revision = 0;
    let mut demand = |h: &mut Harness, start: usize| {
        revision += 1;
        let entries = (start..(start + WINDOW).min(rows))
            .map(|i| {
                attachment += 1;
                entry(&format!("row-{i}"), attachment)
            })
            .collect();
        h.replace(view, revision, entries)
    };
    let mut pending: Vec<JobId> = Vec::new();
    let mut start = 0;
    while start < rows {
        pending.extend(started(&demand(&mut h, start)));
        // Half of the started tasks settle before the next scroll step.
        let settle = pending.len() / 2;
        for job in pending.drain(..settle).collect::<Vec<_>>() {
            pending.extend(started(
                &h.ledger
                    .complete_task(job, TaskOutcome::Published { bytes: 1024 }),
            ));
        }
        start += WINDOW / 2;
    }
    pending.extend(started(&demand(&mut h, 0)));
    while let Some(job) = pending.pop() {
        pending.extend(started(
            &h.ledger
                .complete_task(job, TaskOutcome::Published { bytes: 1024 }),
        ));
    }
    h.ledger.stats()
}

#[test]
fn returning_to_the_same_viewport_leaves_counts_independent_of_distance_scrolled() {
    let expected = DemandStats {
        live_views: 1,
        grants: 20,
        works: 20,
        pinned_display_bytes: 20 * 1024,
        ..DemandStats::default()
    };
    for rows in [100, 1_000, 10_000] {
        assert_eq!(scroll_through(rows), expected, "{rows} rows");
    }
}
