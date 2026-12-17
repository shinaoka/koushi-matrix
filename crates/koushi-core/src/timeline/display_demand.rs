//! #2545 stage 3: the Core display-demand ledger for timeline media.
//!
//! This is the state and task transition layer of
//! [Display media demand and release](../../../../docs/architecture/state-machine.md#display-media-demand-and-release-2545),
//! kept synchronous and free of I/O so every transition is proved headlessly.
//! One ledger serves one account session. It owns the Core side of the
//! contract: renderer views and their replacement sets (Core demand rules 1, 3
//! and 5), grants and shared work deduplicated by source version and rendition,
//! the display task counters and pinned display bytes (Bounds item 3), the
//! account-wide admission order, completion fencing (Core demand rule 4),
//! interim consumers of the migration table and explicit handles opened from a
//! row (Core demand rule 2).
//!
//! The ledger never performs work. Each mutating call returns the
//! [`DemandEffect`]s the caller must carry out (start, cancel, pin a cache hit,
//! withdraw a ready reference, discard a stale writer's own staging), in order.
//! Stage 4 of #2545 drives it from the timeline actor and the typed IPC; until
//! then only the tests below construct it.
#![cfg_attr(not(test), allow(dead_code))]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::time::{Duration, Instant};

use koushi_protocol::TimelineKey;

/// Live views per renderer connection (and at most one per pane).
pub(crate) const TIMELINE_DEMAND_VIEWS_MAX: usize = 8;
/// Entries per replacement set.
pub(crate) const TIMELINE_DEMAND_SET_ENTRIES_MAX: usize = 256;
/// Running display tasks per account (not cancelled, not settled).
pub(crate) const DISPLAY_TASKS_ACTIVE_MAX: usize = 6;
/// Started and not yet settled display tasks per account; the retiring cap.
pub(crate) const DISPLAY_TASKS_UNSETTLED_MAX: usize = 16;
/// One automatic preview rendition.
pub(crate) const DISPLAY_PREVIEW_ENTRY_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Disk bytes per account pinned by live display grants and active-task reservations.
pub(crate) const DISPLAY_PINNED_BYTES_MAX: u64 = 256 * 1024 * 1024;
/// Missing renewal before Core expires a view.
pub(crate) const TIMELINE_DEMAND_VIEW_EXPIRY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ConnectionId(pub(crate) u64);

/// A renderer pane; a pane holds at most one live view.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct PaneId(pub(crate) u64);

/// Core-issued view instance token. Tokens are never reused.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct ViewId(u64);

/// Renderer-assigned attachment ID of one continuous visible-and-demanded interval.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct AttachmentId(pub(crate) u64);

/// Core-issued identity of one started display task.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct JobId(u64);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct HandleId(u64);

/// Consumer identity on an interim (not yet migrated) demand path.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct InterimConsumerId(pub(crate) u64);

/// Stable slot identity: row identity plus a slot name, never a list offset.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct SlotKey {
    pub(crate) row: String,
    pub(crate) slot: String,
}

/// Display purpose of an entry; stage 4 maps every slot kind of the
/// migration table onto it.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[allow(dead_code)]
pub(crate) enum DisplayPurpose {
    InlineMedia,
    QuoteThumbnail,
    Avatar,
    LinkPreview,
    ReceiptImage,
    FilePreview,
}

/// One entry of a replacement set, in the renderer's viewport order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DemandEntry {
    pub(crate) slot: SlotKey,
    pub(crate) attachment: AttachmentId,
    pub(crate) source_revision: u64,
    pub(crate) purpose: DisplayPurpose,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct Generations {
    pub(crate) actor: u64,
    pub(crate) timeline: u64,
}

/// Shared work identity: source version and Core-selected rendition, within
/// this ledger's account and access scope.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct WorkKey {
    pub(crate) source_version: String,
    pub(crate) rendition: String,
}

/// What Core's projection says about one demanded slot.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ResolvedWork {
    pub(crate) work: WorkKey,
    pub(crate) cancellable: bool,
}

/// Core's projection and cache, as the ledger sees them.
pub(crate) trait DemandResolver {
    /// Validates membership and source against the projection and selects the
    /// preview rendition; `None` when the slot is not a member, or its source
    /// revision does not match, or it may not be displayed automatically.
    fn resolve(&self, timeline: &TimelineKey, entry: &DemandEntry) -> Option<ResolvedWork>;
    /// Size of a validated cache entry that can satisfy the work without a task.
    fn validated_cache_size(&self, work: &WorkKey) -> Option<u64>;
    /// Event, source revision and authorization still valid for an explicit open
    /// (exit-wins path of Core demand rule 2).
    fn authorize_original(
        &self,
        timeline: &TimelineKey,
        slot: &SlotKey,
        source_revision: u64,
    ) -> bool;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum DemandEffect {
    StartTask {
        job: JobId,
        work: WorkKey,
        cancellable: bool,
    },
    CancelTask {
        job: JobId,
    },
    /// A validated cache entry satisfied the work; it is pinned for display.
    PinCacheEntry {
        work: WorkKey,
        bytes: u64,
    },
    /// The last display grant went: the ready reference is withdrawn.
    WithdrawReady {
        work: WorkKey,
    },
    /// A fenced or refused completion: the writer discards only its own staging.
    DiscardStaging {
        job: JobId,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TaskOutcome {
    Published { bytes: u64 },
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OpenViewError {
    /// `TIMELINE_DEMAND_VIEWS_MAX` live views on this connection.
    Capacity,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReplaceDemandError {
    /// The token is retired (closed, superseded, expired, connection lost, logout).
    ViewRetired,
    StaleGeneration,
    StaleRevision,
    ConflictingRevision,
    DuplicateSlot,
    /// More than `TIMELINE_DEMAND_SET_ENTRIES_MAX` entries; the view's accepted
    /// set became empty at this revision.
    DemandSetTooLarge,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum OpenHandleError {
    Unavailable,
}

/// Display state of one demanded slot, for the acknowledgement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SlotDemandState {
    /// Installed, no task or cache hit yet (Bounds).
    Deferred,
    /// A task for the work is running.
    Running,
    Ready {
        bytes: u64,
    },
    /// Refused at the preview entry cap: capacity placeholder and explicit open.
    Refused,
    Failed,
    /// Not a projection member or not displayable: no grant.
    Unavailable,
}

/// A refused replacement. `effects` is empty except for `DemandSetTooLarge`,
/// whose rejection installed the empty set and so released the view's grants.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DemandRejection {
    pub(crate) error: ReplaceDemandError,
    pub(crate) effects: Vec<DemandEffect>,
}

impl From<ReplaceDemandError> for DemandRejection {
    fn from(error: ReplaceDemandError) -> Self {
        Self {
            error,
            effects: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DemandAck {
    pub(crate) view: ViewId,
    pub(crate) revision: u64,
    pub(crate) effects: Vec<DemandEffect>,
}

/// Counters for the observable invariants.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct DemandStats {
    pub(crate) live_views: usize,
    pub(crate) grants: usize,
    pub(crate) works: usize,
    pub(crate) deferred_works: usize,
    pub(crate) active_tasks: usize,
    pub(crate) retiring_tasks: usize,
    pub(crate) pinned_display_bytes: u64,
    pub(crate) handles: usize,
    pub(crate) handle_pinned_entries: usize,
    pub(crate) interim_consumers: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum HandleAcquisition {
    Delivered,
    /// The handle was released first: the late acquisition is released on arrival.
    ReleasedOnArrival,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Consumer {
    Grant(ViewId, u64),
    Interim(InterimConsumerId),
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum WorkState {
    Deferred,
    Running(JobId),
    Ready(u64),
    Refused,
    Failed,
}

struct Work {
    state: WorkState,
    cancellable: bool,
    consumers: BTreeMap<Consumer, ()>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TaskPhase {
    Active,
    Retiring,
}

struct Task {
    work: WorkKey,
    phase: TaskPhase,
}

struct InstalledEntry {
    entry: DemandEntry,
    /// `None` when the projection refused the entry (no grant).
    grant: Option<(u64, WorkKey)>,
}

struct View {
    connection: ConnectionId,
    pane: PaneId,
    timeline: TimelineKey,
    generations: Generations,
    last_renewal: Instant,
    accepted: Option<Accepted>,
    entries: Vec<InstalledEntry>,
    /// Sequence of the latest accepted revision, for the account-wide order.
    accepted_seq: u64,
}

struct Accepted {
    revision: u64,
    payload: AcceptedPayload,
}

#[derive(Eq, PartialEq)]
enum AcceptedPayload {
    Entries(Vec<DemandEntry>),
    Oversized(u64),
}

struct Handle {
    preview_pin: Option<WorkKey>,
}

struct InterimConsumer {
    work: WorkKey,
    seq: u64,
}

pub(crate) struct DisplayDemandLedger {
    resolver: Box<dyn DemandResolver + Send>,
    views: BTreeMap<ViewId, View>,
    works: BTreeMap<WorkKey, Work>,
    tasks: BTreeMap<JobId, Task>,
    handles: BTreeMap<HandleId, Handle>,
    handle_pins: HashMap<WorkKey, usize>,
    interim: BTreeMap<InterimConsumerId, InterimConsumer>,
    next_view: u64,
    next_job: u64,
    next_grant: u64,
    next_handle: u64,
    next_seq: u64,
}

impl DisplayDemandLedger {
    pub(crate) fn new(resolver: Box<dyn DemandResolver + Send>) -> Self {
        Self {
            resolver,
            views: BTreeMap::new(),
            works: BTreeMap::new(),
            tasks: BTreeMap::new(),
            handles: BTreeMap::new(),
            handle_pins: HashMap::new(),
            interim: BTreeMap::new(),
            next_view: 1,
            next_job: 1,
            next_grant: 1,
            next_handle: 1,
            next_seq: 1,
        }
    }

    // ---- views ----------------------------------------------------------

    /// Opens a view for a pane. A live view of the same pane is superseded
    /// (retired) first, so a pane never holds two. The open is refused, and no
    /// live view is retired to make room, when the connection already holds
    /// `TIMELINE_DEMAND_VIEWS_MAX` views.
    pub(crate) fn open_view(
        &mut self,
        connection: ConnectionId,
        pane: PaneId,
        timeline: TimelineKey,
        generations: Generations,
        now: Instant,
    ) -> Result<(ViewId, Vec<DemandEffect>), OpenViewError> {
        let mut effects = Vec::new();
        let same_pane = self
            .views
            .iter()
            .find(|(_, view)| view.connection == connection && view.pane == pane)
            .map(|(id, _)| *id);
        let live_on_connection = self
            .views
            .values()
            .filter(|view| view.connection == connection)
            .count();
        if same_pane.is_none() && live_on_connection >= TIMELINE_DEMAND_VIEWS_MAX {
            return Err(OpenViewError::Capacity);
        }
        if let Some(old) = same_pane {
            self.retire_view(old, &mut effects);
        }
        let id = ViewId(self.next_view);
        self.next_view += 1;
        self.views.insert(
            id,
            View {
                connection,
                pane,
                timeline,
                generations,
                last_renewal: now,
                accepted: None,
                entries: Vec::new(),
                accepted_seq: 0,
            },
        );
        self.pump(&mut effects);
        Ok((id, effects))
    }

    pub(crate) fn is_live(&self, view: ViewId) -> bool {
        self.views.contains_key(&view)
    }

    /// Renews a view's expiry clock. Returns false for a retired token.
    pub(crate) fn renew(&mut self, view: ViewId, now: Instant) -> bool {
        match self.views.get_mut(&view) {
            Some(view) => {
                view.last_renewal = now;
                true
            }
            None => false,
        }
    }

    /// Closes a view. A late close of a retired token is a no-op and never
    /// touches a replacement view or a handle.
    pub(crate) fn close_view(&mut self, view: ViewId) -> Vec<DemandEffect> {
        self.retire_views(|id, _| id == view)
    }

    /// Retires every view whose renewal is missing for `TIMELINE_DEMAND_VIEW_EXPIRY`.
    pub(crate) fn expire_idle(&mut self, now: Instant) -> Vec<DemandEffect> {
        self.retire_views(|_, view| {
            now.saturating_duration_since(view.last_renewal) >= TIMELINE_DEMAND_VIEW_EXPIRY
        })
    }

    /// The host reported renderer reload, window destruction or terminal
    /// transport failure for this connection.
    pub(crate) fn connection_lost(&mut self, connection: ConnectionId) -> Vec<DemandEffect> {
        self.retire_views(|_, view| view.connection == connection)
    }

    /// Retires the views of `timeline` opened under other generations.
    pub(crate) fn generation_changed(
        &mut self,
        timeline: &TimelineKey,
        current: Generations,
    ) -> Vec<DemandEffect> {
        self.retire_views(|_, view| &view.timeline == timeline && view.generations != current)
    }

    /// Session change or logout: every view, interim consumer and handle goes.
    /// Redaction, loss of authorization and logout take precedence over reuse.
    pub(crate) fn logout(&mut self) -> Vec<DemandEffect> {
        let mut effects = self.retire_views(|_, _| true);
        let interim: Vec<_> = self.interim.keys().copied().collect();
        for consumer in interim {
            effects.extend(self.release_interim(consumer));
        }
        let handles: Vec<_> = self.handles.keys().copied().collect();
        for handle in handles {
            self.release_handle(handle);
        }
        effects
    }

    fn retire_views(&mut self, mut select: impl FnMut(ViewId, &View) -> bool) -> Vec<DemandEffect> {
        let ids: Vec<ViewId> = self
            .views
            .iter()
            .filter(|(id, view)| select(**id, view))
            .map(|(id, _)| *id)
            .collect();
        let mut effects = Vec::new();
        for id in ids {
            self.retire_view(id, &mut effects);
        }
        self.pump(&mut effects);
        effects
    }

    fn retire_view(&mut self, id: ViewId, effects: &mut Vec<DemandEffect>) {
        if let Some(view) = self.views.remove(&id) {
            for installed in view.entries {
                if let Some((grant, work)) = installed.grant {
                    self.drop_consumer(&work, Consumer::Grant(id, grant), effects);
                }
            }
        }
    }

    // ---- replace demand -------------------------------------------------

    /// Installs a complete replacement set for a view (Core demand rules 3–5).
    /// Additions and removals apply in one step; unchanged slots (same slot,
    /// attachment ID and source revision) keep their grant, and a removed then
    /// re-added slot gets a fresh one. Acknowledgement never waits for capacity
    /// or for cancellation.
    pub(crate) fn replace_demand(
        &mut self,
        view_id: ViewId,
        generations: Generations,
        revision: u64,
        entries: Vec<DemandEntry>,
        now: Instant,
    ) -> Result<DemandAck, DemandRejection> {
        let view = self
            .views
            .get(&view_id)
            .ok_or(ReplaceDemandError::ViewRetired)?;
        if view.generations != generations {
            return Err(ReplaceDemandError::StaleGeneration.into());
        }
        let payload = if entries.len() > TIMELINE_DEMAND_SET_ENTRIES_MAX {
            AcceptedPayload::Oversized(payload_fingerprint(&entries))
        } else {
            AcceptedPayload::Entries(entries)
        };
        if let Some(accepted) = &view.accepted {
            if revision < accepted.revision {
                return Err(ReplaceDemandError::StaleRevision.into());
            }
            if revision == accepted.revision {
                return match (&accepted.payload, &payload) {
                    (AcceptedPayload::Oversized(a), AcceptedPayload::Oversized(b)) if a == b => {
                        Err(ReplaceDemandError::DemandSetTooLarge.into())
                    }
                    (a, b) if a == b => {
                        self.views.get_mut(&view_id).unwrap().last_renewal = now;
                        Ok(DemandAck {
                            view: view_id,
                            revision,
                            effects: Vec::new(),
                        })
                    }
                    _ => Err(ReplaceDemandError::ConflictingRevision.into()),
                };
            }
        }
        if let AcceptedPayload::Entries(entries) = &payload {
            let mut seen = HashSet::new();
            if !entries.iter().all(|entry| seen.insert(&entry.slot)) {
                return Err(ReplaceDemandError::DuplicateSlot.into());
            }
        }

        let mut effects = Vec::new();
        let seq = self.next_seq;
        self.next_seq += 1;
        let mut view = self.views.remove(&view_id).unwrap();
        view.last_renewal = now;
        view.accepted_seq = seq;
        let old_entries = std::mem::take(&mut view.entries);
        let new_entries = match &payload {
            AcceptedPayload::Entries(entries) => entries.clone(),
            AcceptedPayload::Oversized(_) => Vec::new(),
        };
        // Keep grants of unchanged entries; everything else is released after
        // the additions so a work shared by a departing and an arriving slot
        // survives the step.
        let mut keep: HashMap<(SlotKey, AttachmentId, u64), Option<(u64, WorkKey)>> = old_entries
            .into_iter()
            .map(|installed| {
                (
                    (
                        installed.entry.slot.clone(),
                        installed.entry.attachment,
                        installed.entry.source_revision,
                    ),
                    installed.grant,
                )
            })
            .collect();
        for entry in new_entries {
            let key = (entry.slot.clone(), entry.attachment, entry.source_revision);
            let grant = match keep.remove(&key) {
                Some(grant) => grant,
                None => self
                    .resolver
                    .resolve(&view.timeline, &entry)
                    .map(|resolved| {
                        let grant = self.next_grant;
                        self.next_grant += 1;
                        (
                            grant,
                            self.add_consumer(resolved, Consumer::Grant(view_id, grant)),
                        )
                    }),
            };
            view.entries.push(InstalledEntry { entry, grant });
        }
        for (grant, work) in keep.into_values().flatten() {
            self.drop_consumer(&work, Consumer::Grant(view_id, grant), &mut effects);
        }
        let oversized = matches!(payload, AcceptedPayload::Oversized(_));
        view.accepted = Some(Accepted { revision, payload });
        self.views.insert(view_id, view);
        self.pump(&mut effects);
        if oversized {
            // The rejection's releases still happened; the caller runs them.
            return Err(DemandRejection {
                error: ReplaceDemandError::DemandSetTooLarge,
                effects,
            });
        }
        Ok(DemandAck {
            view: view_id,
            revision,
            effects,
        })
    }

    // ---- interim paths --------------------------------------------------

    /// A visible consumer on an interim path (`DownloadMedia`,
    /// `RequestReplyQuoteThumbnail`, avatar bridge, link-preview image).
    pub(crate) fn acquire_interim(
        &mut self,
        consumer: InterimConsumerId,
        resolved: ResolvedWork,
    ) -> Vec<DemandEffect> {
        let mut effects = Vec::new();
        if self.interim.contains_key(&consumer) {
            return effects;
        }
        let seq = self.next_seq;
        self.next_seq += 1;
        let work = resolved.work.clone();
        self.add_consumer(resolved, Consumer::Interim(consumer));
        self.interim.insert(consumer, InterimConsumer { work, seq });
        self.pump(&mut effects);
        effects
    }

    pub(crate) fn release_interim(&mut self, consumer: InterimConsumerId) -> Vec<DemandEffect> {
        let mut effects = Vec::new();
        if let Some(interim) = self.interim.remove(&consumer) {
            self.drop_consumer(&interim.work, Consumer::Interim(consumer), &mut effects);
            self.pump(&mut effects);
        }
        effects
    }

    // ---- tasks ----------------------------------------------------------

    /// A task settled. Its unsettled place and byte reservation return. The
    /// output applies only if a live grant still names this job; otherwise it is
    /// dropped and nothing is restored.
    pub(crate) fn complete_task(&mut self, job: JobId, outcome: TaskOutcome) -> Vec<DemandEffect> {
        let mut effects = Vec::new();
        let Some(task) = self.tasks.remove(&job) else {
            return effects;
        };
        let live = task.phase == TaskPhase::Active
            && self.works.get(&task.work).is_some_and(|work| {
                work.state == WorkState::Running(job) && !work.consumers.is_empty()
            });
        if live {
            let work = self.works.get_mut(&task.work).unwrap();
            match outcome {
                TaskOutcome::Published { bytes } if bytes <= DISPLAY_PREVIEW_ENTRY_MAX_BYTES => {
                    work.state = WorkState::Ready(bytes);
                }
                TaskOutcome::Published { .. } => {
                    work.state = WorkState::Refused;
                    effects.push(DemandEffect::DiscardStaging { job });
                }
                TaskOutcome::Failed => work.state = WorkState::Failed,
            }
        } else if matches!(outcome, TaskOutcome::Published { .. }) {
            effects.push(DemandEffect::DiscardStaging { job });
        }
        self.pump(&mut effects);
        effects
    }

    // ---- explicit handles -----------------------------------------------

    /// An open from a row, processed in channel order (Core demand rule 2).
    /// With the slot's grant still live the handle pins the displayed preview,
    /// if published; otherwise exit has won and the original is validated
    /// against the projection or reported unavailable.
    pub(crate) fn open_from_row(
        &mut self,
        view_id: ViewId,
        slot: &SlotKey,
        attachment: AttachmentId,
        source_revision: u64,
        timeline: &TimelineKey,
    ) -> Result<HandleId, OpenHandleError> {
        let live_work = self.views.get(&view_id).and_then(|view| {
            view.entries.iter().find_map(|installed| {
                let entry = &installed.entry;
                (entry.slot == *slot
                    && entry.attachment == attachment
                    && entry.source_revision == source_revision)
                    .then(|| installed.grant.as_ref().map(|(_, work)| work.clone()))
                    .flatten()
            })
        });
        let preview_pin = match live_work {
            Some(work) => {
                let ready = self
                    .works
                    .get(&work)
                    .is_some_and(|w| matches!(w.state, WorkState::Ready(_)));
                ready.then_some(work)
            }
            None => {
                if !self
                    .resolver
                    .authorize_original(timeline, slot, source_revision)
                {
                    return Err(OpenHandleError::Unavailable);
                }
                None
            }
        };
        if let Some(work) = &preview_pin {
            *self.handle_pins.entry(work.clone()).or_default() += 1;
        }
        let id = HandleId(self.next_handle);
        self.next_handle += 1;
        self.handles.insert(id, Handle { preview_pin });
        Ok(id)
    }

    /// An explicit open that does not come from a row (a save, the gallery).
    pub(crate) fn open_explicit(
        &mut self,
        timeline: &TimelineKey,
        slot: &SlotKey,
        source_revision: u64,
    ) -> Result<HandleId, OpenHandleError> {
        if !self
            .resolver
            .authorize_original(timeline, slot, source_revision)
        {
            return Err(OpenHandleError::Unavailable);
        }
        let id = HandleId(self.next_handle);
        self.next_handle += 1;
        self.handles.insert(id, Handle { preview_pin: None });
        Ok(id)
    }

    /// The original's acquisition for a handle arrived.
    pub(crate) fn handle_acquired(&mut self, handle: HandleId) -> HandleAcquisition {
        if self.handles.contains_key(&handle) {
            HandleAcquisition::Delivered
        } else {
            HandleAcquisition::ReleasedOnArrival
        }
    }

    /// Selection change, close, completion, failure or cancellation.
    pub(crate) fn release_handle(&mut self, handle: HandleId) {
        if let Some(work) = self.handles.remove(&handle).and_then(|h| h.preview_pin)
            && let Some(count) = self.handle_pins.get_mut(&work)
        {
            *count -= 1;
            if *count == 0 {
                self.handle_pins.remove(&work);
            }
        }
    }

    // ---- queries --------------------------------------------------------

    /// Eviction never reclaims an entry a live grant or handle pins.
    pub(crate) fn is_entry_pinned(&self, work: &WorkKey) -> bool {
        self.handle_pins.contains_key(work)
            || self
                .works
                .get(work)
                .is_some_and(|w| !w.consumers.is_empty() && matches!(w.state, WorkState::Ready(_)))
    }

    pub(crate) fn slot_state(&self, view: ViewId, slot: &SlotKey) -> Option<SlotDemandState> {
        let view = self.views.get(&view)?;
        let installed = view.entries.iter().find(|i| i.entry.slot == *slot)?;
        let Some((_, work)) = &installed.grant else {
            return Some(SlotDemandState::Unavailable);
        };
        Some(match self.works[work].state {
            WorkState::Deferred => SlotDemandState::Deferred,
            WorkState::Running(_) => SlotDemandState::Running,
            WorkState::Ready(bytes) => SlotDemandState::Ready { bytes },
            WorkState::Refused => SlotDemandState::Refused,
            WorkState::Failed => SlotDemandState::Failed,
        })
    }

    pub(crate) fn interim_state(&self, consumer: InterimConsumerId) -> Option<SlotDemandState> {
        let interim = self.interim.get(&consumer)?;
        Some(match self.works[&interim.work].state {
            WorkState::Deferred => SlotDemandState::Deferred,
            WorkState::Running(_) => SlotDemandState::Running,
            WorkState::Ready(bytes) => SlotDemandState::Ready { bytes },
            WorkState::Refused => SlotDemandState::Refused,
            WorkState::Failed => SlotDemandState::Failed,
        })
    }

    /// Number of consumers of a piece of work (grants plus interim consumers).
    pub(crate) fn consumers_of(&self, work: &WorkKey) -> usize {
        self.works.get(work).map_or(0, |w| w.consumers.len())
    }

    pub(crate) fn view_grants(&self, view: ViewId) -> usize {
        self.views.get(&view).map_or(0, |v| {
            v.entries.iter().filter(|i| i.grant.is_some()).count()
        })
    }

    pub(crate) fn stats(&self) -> DemandStats {
        let active = self
            .tasks
            .values()
            .filter(|t| t.phase == TaskPhase::Active)
            .count();
        DemandStats {
            live_views: self.views.len(),
            grants: self
                .works
                .values()
                .flat_map(|w| w.consumers.keys())
                .filter(|c| matches!(c, Consumer::Grant(..)))
                .count(),
            works: self.works.len(),
            deferred_works: self
                .works
                .values()
                .filter(|w| w.state == WorkState::Deferred)
                .count(),
            active_tasks: active,
            retiring_tasks: self.tasks.len() - active,
            pinned_display_bytes: self.pinned_display_bytes(),
            handles: self.handles.len(),
            handle_pinned_entries: self.handle_pins.len(),
            interim_consumers: self.interim.len(),
        }
    }

    // ---- internals ------------------------------------------------------

    fn pinned_display_bytes(&self) -> u64 {
        let ready: u64 = self
            .works
            .values()
            .filter(|w| !w.consumers.is_empty())
            .filter_map(|w| match w.state {
                WorkState::Ready(bytes) => Some(bytes),
                _ => None,
            })
            .sum();
        ready + self.tasks.len() as u64 * DISPLAY_PREVIEW_ENTRY_MAX_BYTES
    }

    fn add_consumer(&mut self, resolved: ResolvedWork, consumer: Consumer) -> WorkKey {
        let work = self
            .works
            .entry(resolved.work.clone())
            .or_insert_with(|| Work {
                state: WorkState::Deferred,
                cancellable: resolved.cancellable,
                consumers: BTreeMap::new(),
            });
        work.consumers.insert(consumer, ());
        resolved.work
    }

    /// Removes one consumer. With the last one gone: the ready reference is
    /// withdrawn, deferred work dropped, a running task signalled and moved to
    /// retiring (its reserved place keeps it within the cap), and the work entry
    /// removed so a re-added slot starts afresh.
    fn drop_consumer(
        &mut self,
        key: &WorkKey,
        consumer: Consumer,
        effects: &mut Vec<DemandEffect>,
    ) {
        let Some(work) = self.works.get_mut(key) else {
            return;
        };
        work.consumers.remove(&consumer);
        if !work.consumers.is_empty() {
            return;
        }
        let work = self.works.remove(key).unwrap();
        match work.state {
            WorkState::Running(job) => {
                if let Some(task) = self.tasks.get_mut(&job) {
                    task.phase = TaskPhase::Retiring;
                }
                if work.cancellable {
                    effects.push(DemandEffect::CancelTask { job });
                }
            }
            WorkState::Ready(_) => effects.push(DemandEffect::WithdrawReady { work: key.clone() }),
            WorkState::Deferred | WorkState::Refused | WorkState::Failed => {}
        }
    }

    /// Starts deferred work in the account-wide order: views by descending
    /// acceptance of their latest revision (ties by view instance), one entry
    /// per view per pass in that revision's entry order, then the interim queue
    /// in request order; repeated until a pass admits nothing.
    fn pump(&mut self, effects: &mut Vec<DemandEffect>) {
        loop {
            let mut order: Vec<(u64, ViewId)> = self
                .views
                .iter()
                .map(|(id, v)| (v.accepted_seq, *id))
                .collect();
            order.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            let mut candidates: Vec<WorkKey> = Vec::new();
            for (_, id) in order {
                let view = &self.views[&id];
                if let Some(work) = view.entries.iter().find_map(|i| {
                    i.grant.as_ref().map(|(_, w)| w).filter(|w| {
                        self.works[*w].state == WorkState::Deferred && !candidates.contains(w)
                    })
                }) {
                    candidates.push(work.clone());
                }
            }
            let mut interim: Vec<&InterimConsumer> = self.interim.values().collect();
            interim.sort_by_key(|i| i.seq);
            if let Some(i) = interim.into_iter().find(|i| {
                self.works[&i.work].state == WorkState::Deferred && !candidates.contains(&i.work)
            }) {
                candidates.push(i.work.clone());
            }
            let mut progressed = false;
            for work in candidates {
                progressed |= self.try_admit(&work, effects);
            }
            if !progressed {
                break;
            }
        }
    }

    fn try_admit(&mut self, key: &WorkKey, effects: &mut Vec<DemandEffect>) -> bool {
        let pinned = self.pinned_display_bytes();
        if let Some(bytes) = self.resolver.validated_cache_size(key) {
            if bytes <= DISPLAY_PREVIEW_ENTRY_MAX_BYTES
                && pinned + bytes <= DISPLAY_PINNED_BYTES_MAX
            {
                self.works.get_mut(key).unwrap().state = WorkState::Ready(bytes);
                effects.push(DemandEffect::PinCacheEntry {
                    work: key.clone(),
                    bytes,
                });
                return true;
            }
            if bytes > DISPLAY_PREVIEW_ENTRY_MAX_BYTES {
                self.works.get_mut(key).unwrap().state = WorkState::Refused;
                return true;
            }
            return false;
        }
        let active = self
            .tasks
            .values()
            .filter(|t| t.phase == TaskPhase::Active)
            .count();
        if active >= DISPLAY_TASKS_ACTIVE_MAX
            || self.tasks.len() >= DISPLAY_TASKS_UNSETTLED_MAX
            || pinned + DISPLAY_PREVIEW_ENTRY_MAX_BYTES > DISPLAY_PINNED_BYTES_MAX
        {
            return false;
        }
        let job = JobId(self.next_job);
        self.next_job += 1;
        let work = self.works.get_mut(key).unwrap();
        work.state = WorkState::Running(job);
        self.tasks.insert(
            job,
            Task {
                work: key.clone(),
                phase: TaskPhase::Active,
            },
        );
        effects.push(DemandEffect::StartTask {
            job,
            work: key.clone(),
            cancellable: work.cancellable,
        });
        true
    }
}

fn payload_fingerprint(entries: &[DemandEntry]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    entries.len().hash(&mut hasher);
    for entry in entries {
        entry.slot.hash(&mut hasher);
        entry.attachment.hash(&mut hasher);
        entry.source_revision.hash(&mut hasher);
        entry.purpose.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests;
