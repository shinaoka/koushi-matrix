//! Display media demand ledger (#2545 stage 3).
//!
//! The Core half of the contract in `docs/architecture/state-machine.md`,
//! "Display media demand and release": views, replace-demand sets, per-slot
//! grants, shared work deduplicated by source version and rendition, the
//! display task and pinned-byte accounting of Bounds, the account-wide start
//! order, fenced completions, and the viewer/save handles that are outside the
//! display counters.
//!
//! The ledger is synchronous and owns no I/O. One ledger serves one account
//! session; its owner (the account actor) calls it in one serialized order,
//! which is the per-view serialized channel of Core demand rules 2 and 3. Task
//! starts, cancellation signals and staging discards are returned as
//! [`DemandEffect`]s for the executor to perform; their completions come back
//! through [`DisplayDemandLedger::complete_task`]. Release never waits for a
//! task: a task whose last grant goes becomes *retiring* work in the same step
//! and its later completion is fenced (Core demand rule 4).
//!
//! Projection membership, rendition choice and cache validation stay with the
//! caller through [`DemandResolver`]; the ledger never sees bytes, paths, DOM
//! nodes or scroll coordinates. Typed IPC and React wiring are stage 4.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use koushi_protocol::ids::TimelineKey;

/// Live views per renderer connection (at most one per pane).
pub const TIMELINE_DEMAND_VIEWS_MAX: usize = 8;
/// Entries per replacement set.
pub const TIMELINE_DEMAND_SET_ENTRIES_MAX: usize = 256;
/// Running display tasks per account (not cancelled, not settled).
pub const DISPLAY_TASKS_ACTIVE_MAX: usize = 6;
/// Started and not yet settled display tasks per account, active and retiring.
pub const DISPLAY_TASKS_UNSETTLED_MAX: usize = 16;
/// One automatic preview rendition.
pub const DISPLAY_PREVIEW_ENTRY_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// Disk bytes per account pinned by live display grants and task reservations.
pub const DISPLAY_PINNED_BYTES_MAX: u64 = 256 * 1024 * 1024;
/// Missing renewal before Core expires a view.
pub const TIMELINE_DEMAND_VIEW_EXPIRY: Duration = Duration::from_secs(60);

/// One renderer connection (a WebView load) of the account session.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DemandConnectionId(pub u64);

/// A renderer pane; a connection holds at most one live view per pane.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DemandPaneId(pub String);

/// Core-issued view instance. Never reused, so a retired token stays retired.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DemandViewId(u64);

impl DemandViewId {
    pub fn get(self) -> u64 {
        self.0
    }
}

/// Actor and timeline generations a view was opened under.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct DemandGenerations {
    pub actor: u64,
    pub timeline: u64,
}

/// Stable slot identity: row identity plus slot name, never a list offset.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DemandSlotKey {
    pub row: String,
    pub slot: String,
}

impl DemandSlotKey {
    pub fn new(row: impl Into<String>, slot: impl Into<String>) -> Self {
        Self {
            row: row.into(),
            slot: slot.into(),
        }
    }
}

/// Renderer attachment ID; fresh at the start of every visible-and-demanded
/// interval.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DemandAttachmentId(pub u64);

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum DisplayPurpose {
    InlineImage,
    AnimatedImage,
    VideoPoster,
    FilePreview,
    QuoteThumbnail,
    Avatar,
    LinkPreviewImage,
    ReceiptImage,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct DemandEntry {
    pub slot: DemandSlotKey,
    pub attachment: DemandAttachmentId,
    pub source_revision: u64,
    pub purpose: DisplayPurpose,
}

/// One complete replacement set, entries in the renderer's viewport order.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct DemandSet {
    pub revision: u64,
    pub entries: Vec<DemandEntry>,
}

/// Shared work identity within the account: source version plus rendition.
/// Compatible demands with the same key share one piece of work.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DisplayWorkKey {
    pub source_version: String,
    pub rendition: String,
}

/// The caller's projection, rendition choice and validated cache.
pub trait DemandResolver {
    /// The display rendition for a demanded slot, or `None` when the entry
    /// fails membership or source validation against the projection.
    fn resolve_display(&self, key: &TimelineKey, entry: &DemandEntry) -> Option<DisplayWorkKey>;
    /// The original for an explicit open or save, validated by event, source
    /// revision and authorization against the projection or quote ledger.
    fn resolve_original(
        &self,
        key: &TimelineKey,
        row: &str,
        source_revision: u64,
    ) -> Option<DisplayWorkKey>;
    /// Size of a validated, version-specific cache entry for `work`, if any.
    fn validated_cache_bytes(&self, work: &DisplayWorkKey) -> Option<u64>;
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DisplayJobId(u64);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct InterimConsumerId(u64);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MediaHandleId(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaHandleKind {
    Viewer,
    Save,
}

/// Work the executor performs on the ledger's behalf.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DemandEffect {
    /// Start a display task (fetch, read or rendition job).
    StartTask {
        job: DisplayJobId,
        work: DisplayWorkKey,
    },
    /// Signal cancellation; the ledger does not wait for it.
    CancelTask { job: DisplayJobId },
    /// A fenced completion: discard only this job's own staging output.
    DiscardStaging { job: DisplayJobId },
    /// The display ready reference for `work` is withdrawn.
    WithdrawReady { work: DisplayWorkKey },
    /// Start or join the original's acquisition for a handle (not a display task).
    AcquireOriginal {
        handle: MediaHandleId,
        work: DisplayWorkKey,
    },
    /// A handle's late acquisition arrived after it ended; release it.
    ReleaseLateAcquisition {
        handle: MediaHandleId,
        work: DisplayWorkKey,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DemandError {
    /// `TIMELINE_DEMAND_VIEWS_MAX` live views already exist on the connection.
    ViewCapacity,
    /// Closed, expired, superseded, disconnected or never issued.
    ViewRetired,
    StaleGeneration,
    StaleRevision,
    /// A different payload for an already accepted revision.
    ConflictingRevision,
    /// The same slot twice in one set.
    DuplicateSlot,
    /// More than `TIMELINE_DEMAND_SET_ENTRIES_MAX` entries; the empty set was
    /// installed at this revision.
    DemandSetTooLarge,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReplaceAck {
    pub view: DemandViewId,
    pub revision: u64,
    /// Entries that failed validation and hold no grant.
    pub unavailable: Vec<DemandSlotKey>,
}

/// What Core holds for one demanded slot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlotAdmission {
    /// Installed, waiting for a task place or byte headroom.
    Deferred,
    /// Admitted: its task is running.
    Running,
    /// Admitted: a published or validated cache entry is pinned.
    Ready {
        bytes: u64,
    },
    /// Refused at a bound (entry larger than `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`).
    Refused,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskOutcome {
    Published { bytes: u64 },
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CompletionDisposition {
    Applied,
    /// Larger than `DISPLAY_PREVIEW_ENTRY_MAX_BYTES`; consumers settle `Refused`.
    Refused,
    /// No live grant names the job: output dropped, nothing restored.
    Fenced,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenOutcome {
    /// The row grant was live: the handle pinned the displayed preview
    /// (when one was published) in the same step.
    FromLiveGrant { preview_pinned: bool },
    /// Exit had won; the original is acquired independently.
    Independent,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct DemandStats {
    pub live_views: usize,
    pub live_grants: usize,
    pub interim_consumers: usize,
    pub works: usize,
    pub deferred_works: usize,
    pub active_tasks: usize,
    pub retiring_tasks: usize,
    pub pinned_bytes: u64,
    pub handles: usize,
}

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
enum Consumer {
    Grant(DemandViewId, u64),
    Interim(InterimConsumerId),
}

#[derive(Debug)]
enum WorkState {
    /// Waiting for capacity; `Some(bytes)` is a validated cache entry that
    /// needs only pinned-byte headroom, `None` needs a task.
    Deferred(Option<u64>),
    Running(DisplayJobId),
    Ready(u64),
    Refused,
    Failed,
}

#[derive(Debug)]
struct Work {
    consumers: BTreeSet<Consumer>,
    state: WorkState,
}

#[derive(Debug)]
struct Grant {
    entry: DemandEntry,
    work: DisplayWorkKey,
}

#[derive(Debug)]
struct View {
    connection: DemandConnectionId,
    pane: DemandPaneId,
    key: TimelineKey,
    generations: DemandGenerations,
    accepted: Option<DemandSet>,
    accepted_seq: u64,
    /// Grants of the accepted set, by grant number, in entry order.
    grants: BTreeMap<u64, Grant>,
    renewed_at: Instant,
}

#[derive(Debug)]
struct Interim {
    work: DisplayWorkKey,
}

#[derive(Debug)]
struct Handle {
    kind: MediaHandleKind,
    original: DisplayWorkKey,
    preview_pin: Option<(DisplayWorkKey, u64)>,
}

/// Per-account display demand state. See the module docs.
#[derive(Debug, Default)]
pub struct DisplayDemandLedger {
    next_id: u64,
    acceptance_seq: u64,
    views: BTreeMap<DemandViewId, View>,
    interim: BTreeMap<InterimConsumerId, Interim>,
    works: BTreeMap<DisplayWorkKey, Work>,
    active: BTreeMap<DisplayJobId, DisplayWorkKey>,
    retiring: BTreeSet<DisplayJobId>,
    handles: BTreeMap<MediaHandleId, Handle>,
    effects: Vec<DemandEffect>,
}

impl DisplayDemandLedger {
    pub fn new() -> Self {
        Self::default()
    }

    fn fresh_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Drain the effects produced since the last call, in order.
    pub fn take_effects(&mut self) -> Vec<DemandEffect> {
        std::mem::take(&mut self.effects)
    }

    // ---- views -------------------------------------------------------------

    /// Open a view for `pane`. A live view on the same pane is superseded
    /// (retired as on close) and does not count against the limit.
    pub fn open_view(
        &mut self,
        connection: DemandConnectionId,
        pane: DemandPaneId,
        key: TimelineKey,
        generations: DemandGenerations,
        now: Instant,
    ) -> Result<DemandViewId, DemandError> {
        let superseded = self
            .views
            .iter()
            .find(|(_, view)| view.connection == connection && view.pane == pane)
            .map(|(id, _)| *id);
        let live = self
            .views
            .values()
            .filter(|view| view.connection == connection)
            .count()
            - usize::from(superseded.is_some());
        if live >= TIMELINE_DEMAND_VIEWS_MAX {
            return Err(DemandError::ViewCapacity);
        }
        if let Some(old) = superseded {
            self.retire_view(old);
        }
        let id = DemandViewId(self.fresh_id());
        self.views.insert(
            id,
            View {
                connection,
                pane,
                key,
                generations,
                accepted: None,
                accepted_seq: 0,
                grants: BTreeMap::new(),
                renewed_at: now,
            },
        );
        Ok(id)
    }

    /// Renew a live view; `false` when it is retired.
    pub fn renew(&mut self, view: DemandViewId, now: Instant) -> bool {
        match self.views.get_mut(&view) {
            Some(live) => {
                live.renewed_at = now;
                true
            }
            None => false,
        }
    }

    /// Close a view. A late or repeated close of a retired token is a no-op
    /// and cannot affect a replacement view or a handle.
    pub fn close_view(&mut self, view: DemandViewId) -> bool {
        if !self.views.contains_key(&view) {
            return false;
        }
        self.retire_view(view);
        self.pump();
        true
    }

    /// Expire views whose renewal is older than `TIMELINE_DEMAND_VIEW_EXPIRY`.
    pub fn expire(&mut self, now: Instant) -> Vec<DemandViewId> {
        let expired: Vec<_> = self
            .views
            .iter()
            .filter(|(_, view)| {
                now.saturating_duration_since(view.renewed_at) >= TIMELINE_DEMAND_VIEW_EXPIRY
            })
            .map(|(id, _)| *id)
            .collect();
        for id in &expired {
            self.retire_view(*id);
        }
        self.pump();
        expired
    }

    /// Renderer reload, window destruction or terminal transport failure.
    pub fn connection_lost(&mut self, connection: DemandConnectionId) -> Vec<DemandViewId> {
        let lost: Vec<_> = self
            .views
            .iter()
            .filter(|(_, view)| view.connection == connection)
            .map(|(id, _)| *id)
            .collect();
        for id in &lost {
            self.retire_view(*id);
        }
        self.pump();
        lost
    }

    /// Retire every view of `key` opened under other generations.
    pub fn generation_changed(
        &mut self,
        key: &TimelineKey,
        current: DemandGenerations,
    ) -> Vec<DemandViewId> {
        let stale: Vec<_> = self
            .views
            .iter()
            .filter(|(_, view)| &view.key == key && view.generations != current)
            .map(|(id, _)| *id)
            .collect();
        for id in &stale {
            self.retire_view(*id);
        }
        self.pump();
        stale
    }

    /// Logout or session change: every view, interim consumer and handle ends.
    /// Logout takes precedence over reuse, so handles (including saves) end too.
    pub fn session_ended(&mut self) {
        let views: Vec<_> = self.views.keys().copied().collect();
        for id in views {
            self.retire_view(id);
        }
        let interim: Vec<_> = self.interim.keys().copied().collect();
        for id in interim {
            self.release_consumer_of_interim(id);
        }
        self.handles.clear();
        // Nothing may start after logout: deferred work has no consumers left.
    }

    fn retire_view(&mut self, id: DemandViewId) {
        if let Some(view) = self.views.remove(&id) {
            for (number, grant) in view.grants {
                self.release_consumer(Consumer::Grant(id, number), &grant.work);
            }
        }
    }

    // ---- replace demand ----------------------------------------------------

    /// Install a complete demand set for `view` (Core demand rules 1, 3 and 4).
    pub fn replace(
        &mut self,
        view_id: DemandViewId,
        generations: DemandGenerations,
        set: DemandSet,
        resolver: &dyn DemandResolver,
        now: Instant,
    ) -> Result<ReplaceAck, DemandError> {
        let view = self.views.get(&view_id).ok_or(DemandError::ViewRetired)?;
        if view.generations != generations {
            return Err(DemandError::StaleGeneration);
        }
        if let Some(accepted) = &view.accepted {
            if set.revision < accepted.revision {
                return Err(DemandError::StaleRevision);
            }
            if set.revision == accepted.revision {
                if accepted.entries != set.entries {
                    return Err(DemandError::ConflictingRevision);
                }
                let unavailable = Self::unavailable_of(view, accepted);
                self.views.get_mut(&view_id).expect("live").renewed_at = now;
                return Ok(ReplaceAck {
                    view: view_id,
                    revision: set.revision,
                    unavailable,
                });
            }
        }
        let mut seen = BTreeSet::new();
        if !set.entries.iter().all(|entry| seen.insert(&entry.slot)) {
            return Err(DemandError::DuplicateSlot);
        }
        if set.entries.len() > TIMELINE_DEMAND_SET_ENTRIES_MAX {
            self.install(
                view_id,
                DemandSet {
                    revision: set.revision,
                    entries: Vec::new(),
                },
                resolver,
                now,
            );
            return Err(DemandError::DemandSetTooLarge);
        }
        let revision = set.revision;
        let unavailable = self.install(view_id, set, resolver, now);
        Ok(ReplaceAck {
            view: view_id,
            revision,
            unavailable,
        })
    }

    fn unavailable_of(view: &View, set: &DemandSet) -> Vec<DemandSlotKey> {
        set.entries
            .iter()
            .filter(|entry| !view.grants.values().any(|grant| grant.entry == **entry))
            .map(|entry| entry.slot.clone())
            .collect()
    }

    fn install(
        &mut self,
        view_id: DemandViewId,
        set: DemandSet,
        resolver: &dyn DemandResolver,
        now: Instant,
    ) -> Vec<DemandSlotKey> {
        self.acceptance_seq += 1;
        let seq = self.acceptance_seq;
        let view = self.views.get_mut(&view_id).expect("live view");
        let key = view.key.clone();
        let mut old: Vec<(u64, Grant)> = std::mem::take(&mut view.grants).into_iter().collect();
        let mut kept = Vec::new();
        let mut added = Vec::new();
        let mut unavailable = Vec::new();
        for entry in &set.entries {
            // An unchanged slot (same attachment, source and purpose) keeps its grant.
            if let Some(index) = old.iter().position(|(_, grant)| grant.entry == *entry) {
                kept.push(old.remove(index));
                continue;
            }
            match resolver.resolve_display(&key, entry) {
                Some(work) => added.push((entry.clone(), work)),
                None => unavailable.push(entry.slot.clone()),
            }
        }
        view.accepted = Some(set.clone());
        view.accepted_seq = seq;
        view.renewed_at = now;
        // Removals first, then additions, in one step: a removed then re-added
        // slot gets a fresh grant (and a fresh job unless a cache entry serves it).
        for (number, grant) in old {
            self.release_consumer(Consumer::Grant(view_id, number), &grant.work);
        }
        let mut grants: BTreeMap<u64, Grant> = kept.into_iter().collect();
        let mut numbered = Vec::new();
        for (entry, work) in added {
            let number = self.fresh_id();
            numbered.push((number, work.clone()));
            grants.insert(number, Grant { entry, work });
        }
        // Entry order for the start order is recovered from `accepted`.
        self.views.get_mut(&view_id).expect("live view").grants = grants;
        for (number, work) in numbered {
            self.add_consumer(Consumer::Grant(view_id, number), work, resolver);
        }
        self.pump();
        unavailable
    }

    // ---- interim paths -----------------------------------------------------

    /// An interim consumer (`DownloadMedia`, `RequestReplyQuoteThumbnail`,
    /// avatar bridge, link-preview image) for one visible slot.
    pub fn acquire_interim(
        &mut self,
        work: DisplayWorkKey,
        resolver: &dyn DemandResolver,
    ) -> InterimConsumerId {
        let id = InterimConsumerId(self.fresh_id());
        self.interim.insert(id, Interim { work: work.clone() });
        self.add_consumer(Consumer::Interim(id), work, resolver);
        self.pump();
        id
    }

    pub fn release_interim(&mut self, id: InterimConsumerId) -> bool {
        let released = self.release_consumer_of_interim(id);
        self.pump();
        released
    }

    fn release_consumer_of_interim(&mut self, id: InterimConsumerId) -> bool {
        match self.interim.remove(&id) {
            Some(interim) => {
                self.release_consumer(Consumer::Interim(id), &interim.work);
                true
            }
            None => false,
        }
    }

    // ---- shared work -------------------------------------------------------

    fn add_consumer(
        &mut self,
        consumer: Consumer,
        work_key: DisplayWorkKey,
        resolver: &dyn DemandResolver,
    ) {
        if let Some(work) = self.works.get_mut(&work_key) {
            work.consumers.insert(consumer);
            return;
        }
        let mut consumers = BTreeSet::new();
        consumers.insert(consumer);
        let state = match resolver.validated_cache_bytes(&work_key) {
            Some(bytes) if bytes > DISPLAY_PREVIEW_ENTRY_MAX_BYTES => WorkState::Refused,
            Some(bytes) if self.pinned_bytes() + bytes <= DISPLAY_PINNED_BYTES_MAX => {
                WorkState::Ready(bytes)
            }
            cached => WorkState::Deferred(cached),
        };
        self.works.insert(work_key, Work { consumers, state });
    }

    fn release_consumer(&mut self, consumer: Consumer, work_key: &DisplayWorkKey) {
        let Some(work) = self.works.get_mut(work_key) else {
            return;
        };
        work.consumers.remove(&consumer);
        if !work.consumers.is_empty() {
            return;
        }
        let work = self.works.remove(work_key).expect("present");
        match work.state {
            WorkState::Running(job) => {
                self.active.remove(&job);
                self.retiring.insert(job);
                self.effects.push(DemandEffect::CancelTask { job });
            }
            WorkState::Ready(_) => self.effects.push(DemandEffect::WithdrawReady {
                work: work_key.clone(),
            }),
            WorkState::Deferred(_) | WorkState::Refused | WorkState::Failed => {}
        }
    }

    /// A display task settled. Applied only while a live consumer still names
    /// the job; otherwise fenced (Core demand rule 4).
    pub fn complete_task(
        &mut self,
        job: DisplayJobId,
        outcome: TaskOutcome,
    ) -> CompletionDisposition {
        if self.retiring.remove(&job) {
            self.effects.push(DemandEffect::DiscardStaging { job });
            self.pump();
            return CompletionDisposition::Fenced;
        }
        let Some(work_key) = self.active.remove(&job) else {
            // Unknown or already settled: nothing to restore.
            return CompletionDisposition::Fenced;
        };
        let work = self.works.get_mut(&work_key).expect("active work is live");
        let disposition = match outcome {
            TaskOutcome::Published { bytes } if bytes > DISPLAY_PREVIEW_ENTRY_MAX_BYTES => {
                work.state = WorkState::Refused;
                self.effects.push(DemandEffect::DiscardStaging { job });
                CompletionDisposition::Refused
            }
            TaskOutcome::Published { bytes } => {
                work.state = WorkState::Ready(bytes);
                CompletionDisposition::Applied
            }
            TaskOutcome::Failed => {
                work.state = WorkState::Failed;
                CompletionDisposition::Applied
            }
        };
        self.pump();
        disposition
    }

    /// Start deferred work in the account-wide order while capacity allows.
    fn pump(&mut self) {
        for work_key in self.start_order() {
            let cached = match self.works.get(&work_key).map(|work| &work.state) {
                Some(WorkState::Deferred(cached)) => *cached,
                _ => continue,
            };
            if let Some(bytes) = cached {
                if self.pinned_bytes() + bytes <= DISPLAY_PINNED_BYTES_MAX {
                    self.works.get_mut(&work_key).expect("deferred work").state =
                        WorkState::Ready(bytes);
                }
                continue;
            }
            let can_task = self.active.len() < DISPLAY_TASKS_ACTIVE_MAX
                && self.active.len() + self.retiring.len() < DISPLAY_TASKS_UNSETTLED_MAX
                && self.pinned_bytes() + DISPLAY_PREVIEW_ENTRY_MAX_BYTES
                    <= DISPLAY_PINNED_BYTES_MAX;
            if !can_task {
                continue;
            }
            let job = DisplayJobId(self.fresh_id());
            self.works.get_mut(&work_key).expect("deferred work").state = WorkState::Running(job);
            self.active.insert(job, work_key.clone());
            self.effects.push(DemandEffect::StartTask {
                job,
                work: work_key,
            });
        }
    }

    /// Deferred work in the contract's order: views by descending acceptance
    /// of their latest revision (ties by view), one entry per view per pass,
    /// entry order within a view; interim consumers in request order take one
    /// turn after the views in each pass.
    fn start_order(&self) -> Vec<DisplayWorkKey> {
        let is_deferred = |work: &DisplayWorkKey| {
            matches!(
                self.works.get(work).map(|w| &w.state),
                Some(WorkState::Deferred(_))
            )
        };
        let mut views: Vec<(&DemandViewId, &View)> = self.views.iter().collect();
        views.sort_by(|(a_id, a), (b_id, b)| {
            b.accepted_seq.cmp(&a.accepted_seq).then(a_id.cmp(b_id))
        });
        let mut queues: Vec<Vec<DisplayWorkKey>> = views
            .iter()
            .map(|(_, view)| {
                let mut grants: Vec<&Grant> = view.grants.values().collect();
                if let Some(accepted) = &view.accepted {
                    let order: HashMap<&DemandSlotKey, usize> = accepted
                        .entries
                        .iter()
                        .enumerate()
                        .map(|(index, entry)| (&entry.slot, index))
                        .collect();
                    grants.sort_by_key(|grant| order.get(&grant.entry.slot).copied());
                }
                grants
                    .into_iter()
                    .map(|grant| grant.work.clone())
                    .filter(|work| is_deferred(work))
                    .collect()
            })
            .collect();
        queues.push(
            self.interim
                .values()
                .map(|interim| interim.work.clone())
                .filter(|work| is_deferred(work))
                .collect(),
        );
        let mut order = Vec::new();
        let mut seen = BTreeSet::new();
        let mut cursors = vec![0_usize; queues.len()];
        loop {
            let mut progressed = false;
            for (queue, cursor) in queues.iter_mut().zip(cursors.iter_mut()) {
                while *cursor < queue.len() {
                    let work = &queue[*cursor];
                    *cursor += 1;
                    if seen.insert(work.clone()) {
                        order.push(work.clone());
                        progressed = true;
                        break;
                    }
                }
            }
            if !progressed {
                break;
            }
        }
        order
    }

    // ---- handles -----------------------------------------------------------

    /// An explicit open from a row (Core demand rule 2), processed in channel
    /// order with the view's replacements.
    #[allow(clippy::too_many_arguments)]
    pub fn open_from_row(
        &mut self,
        key: &TimelineKey,
        view: DemandViewId,
        slot: &DemandSlotKey,
        attachment: DemandAttachmentId,
        source_revision: u64,
        resolver: &dyn DemandResolver,
    ) -> Result<(MediaHandleId, OpenOutcome), MediaUnavailable> {
        let live_grant = self.views.get(&view).and_then(|live| {
            live.grants.values().find(|grant| {
                grant.entry.slot == *slot
                    && grant.entry.attachment == attachment
                    && grant.entry.source_revision == source_revision
            })
        });
        let preview_pin = live_grant.and_then(|grant| match self.works.get(&grant.work) {
            Some(Work {
                state: WorkState::Ready(bytes),
                ..
            }) => Some((grant.work.clone(), *bytes)),
            _ => None,
        });
        let from_live_grant = live_grant.is_some();
        let original = resolver
            .resolve_original(key, &slot.row, source_revision)
            .ok_or(MediaUnavailable)?;
        let outcome = if from_live_grant {
            OpenOutcome::FromLiveGrant {
                preview_pinned: preview_pin.is_some(),
            }
        } else {
            OpenOutcome::Independent
        };
        let id = self.insert_handle(MediaHandleKind::Viewer, original, preview_pin);
        Ok((id, outcome))
    }

    /// An accepted save: its own consumer, independent of any viewer.
    pub fn start_save(
        &mut self,
        key: &TimelineKey,
        row: &str,
        source_revision: u64,
        resolver: &dyn DemandResolver,
    ) -> Result<MediaHandleId, MediaUnavailable> {
        let original = resolver
            .resolve_original(key, row, source_revision)
            .ok_or(MediaUnavailable)?;
        Ok(self.insert_handle(MediaHandleKind::Save, original, None))
    }

    fn insert_handle(
        &mut self,
        kind: MediaHandleKind,
        original: DisplayWorkKey,
        preview_pin: Option<(DisplayWorkKey, u64)>,
    ) -> MediaHandleId {
        let id = MediaHandleId(self.fresh_id());
        self.effects.push(DemandEffect::AcquireOriginal {
            handle: id,
            work: original.clone(),
        });
        self.handles.insert(
            id,
            Handle {
                kind,
                original,
                preview_pin,
            },
        );
        id
    }

    /// Close, selection change, completion, failure or cancellation.
    pub fn release_handle(&mut self, handle: MediaHandleId) -> bool {
        self.handles.remove(&handle).is_some()
    }

    /// The original's acquisition for `handle` arrived. `false` when the
    /// handle already ended: the late acquisition is released on arrival.
    pub fn original_acquired(&mut self, handle: MediaHandleId, work: DisplayWorkKey) -> bool {
        if self.handles.contains_key(&handle) {
            return true;
        }
        self.effects
            .push(DemandEffect::ReleaseLateAcquisition { handle, work });
        false
    }

    pub fn handle_kind(&self, handle: MediaHandleId) -> Option<MediaHandleKind> {
        self.handles.get(&handle).map(|h| h.kind)
    }

    pub fn handle_original(&self, handle: MediaHandleId) -> Option<&DisplayWorkKey> {
        self.handles.get(&handle).map(|h| &h.original)
    }

    // ---- observation -------------------------------------------------------

    /// Whether eviction must keep the entry for `work`: a live display
    /// consumer with a published entry, or a handle's own pin.
    pub fn is_entry_pinned(&self, work: &DisplayWorkKey) -> bool {
        matches!(
            self.works.get(work),
            Some(Work {
                state: WorkState::Ready(_),
                ..
            })
        ) || self.handles.values().any(|handle| {
            handle
                .preview_pin
                .as_ref()
                .is_some_and(|(pinned, _)| pinned == work)
        })
    }

    pub fn slot_admission(
        &self,
        view: DemandViewId,
        slot: &DemandSlotKey,
    ) -> Option<SlotAdmission> {
        let grant = self
            .views
            .get(&view)?
            .grants
            .values()
            .find(|grant| grant.entry.slot == *slot)?;
        let work = self.works.get(&grant.work)?;
        Some(match work.state {
            WorkState::Deferred(_) => SlotAdmission::Deferred,
            WorkState::Running(_) => SlotAdmission::Running,
            WorkState::Ready(bytes) => SlotAdmission::Ready { bytes },
            WorkState::Refused => SlotAdmission::Refused,
            WorkState::Failed => SlotAdmission::Failed,
        })
    }

    /// The attachment ID Core holds a grant for, if any.
    pub fn granted_attachment(
        &self,
        view: DemandViewId,
        slot: &DemandSlotKey,
    ) -> Option<DemandAttachmentId> {
        self.views
            .get(&view)?
            .grants
            .values()
            .find(|grant| grant.entry.slot == *slot)
            .map(|grant| grant.entry.attachment)
    }

    pub fn interim_admission(&self, id: InterimConsumerId) -> Option<SlotAdmission> {
        let work = self.works.get(&self.interim.get(&id)?.work)?;
        Some(match work.state {
            WorkState::Deferred(_) => SlotAdmission::Deferred,
            WorkState::Running(_) => SlotAdmission::Running,
            WorkState::Ready(bytes) => SlotAdmission::Ready { bytes },
            WorkState::Refused => SlotAdmission::Refused,
            WorkState::Failed => SlotAdmission::Failed,
        })
    }

    /// Display consumers (grants and interim) of `work`.
    pub fn consumers_of(&self, work: &DisplayWorkKey) -> usize {
        self.works.get(work).map_or(0, |w| w.consumers.len())
    }

    pub fn is_view_live(&self, view: DemandViewId) -> bool {
        self.views.contains_key(&view)
    }

    pub fn view_grants(&self, view: DemandViewId) -> usize {
        self.views.get(&view).map_or(0, |v| v.grants.len())
    }

    /// Pinned display bytes: each running or retiring task's reservation plus
    /// each published entry with a live display consumer, counted once.
    pub fn pinned_bytes(&self) -> u64 {
        let reservations =
            (self.active.len() + self.retiring.len()) as u64 * DISPLAY_PREVIEW_ENTRY_MAX_BYTES;
        let published: u64 = self
            .works
            .values()
            .filter_map(|work| match work.state {
                WorkState::Ready(bytes) => Some(bytes),
                _ => None,
            })
            .sum();
        reservations + published
    }

    pub fn stats(&self) -> DemandStats {
        DemandStats {
            live_views: self.views.len(),
            live_grants: self.views.values().map(|v| v.grants.len()).sum(),
            interim_consumers: self.interim.len(),
            works: self.works.len(),
            deferred_works: self
                .works
                .values()
                .filter(|w| matches!(w.state, WorkState::Deferred(_)))
                .count(),
            active_tasks: self.active.len(),
            retiring_tasks: self.retiring.len(),
            pinned_bytes: self.pinned_bytes(),
            handles: self.handles.len(),
        }
    }
}

/// The open failed validation: redacted or replaced source, loss of
/// authorization, logout, or an event outside every projection and ledger.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MediaUnavailable;
