//! #1668: an event jump anchors the main pane on a `Focused` timeline whose
//! `/context` page ends before the present. Forward pagination of that key is
//! the only way to reach newer history, so it must extend the focused
//! projection until the SDK reports the live end.
//!
//! #1675: the same key reaches older history around the jump target through
//! backward pagination.

use koushi_protocol::CoreEvent;
use koushi_protocol::event::{PaginationState, TimelineDiff, TimelineEvent};

use super::diagnostics::anchored_seed_stall_line;
use super::event_wait::{wait_for_initial_items, wait_for_send_completed_with_stall};
use super::registry::EVENT_TIMEOUT;
use super::{
    ActivityState, AppCommand, ComposerDocument, CoreCommand, CoreConnection, PaginationDirection,
    SearchCrawlerSettings, SearchCrawlerSpeed, SettingsPatch, TimelineCommand, TimelineKey,
    TimelineKind,
};

/// Prior background-backfill settings captured before isolating the anchored
/// cache gap so they can be restored once the anchored stages finish (#1634).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(super) struct AnchoredGapIsolationGuard {
    pub(super) restore_search_crawler: Option<SearchCrawlerSettings>,
}

/// Closes Activity if open and waits for the snapshot to reflect
/// `ActivityState::Closed` (#1634).
pub(super) async fn close_activity_for_qa(
    conn: &mut CoreConnection,
    label: &str,
) -> Result<(), String> {
    if matches!(conn.snapshot().activity, ActivityState::Closed { .. }) {
        return Ok(());
    }
    let close_id = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::CloseActivity {
        request_id: close_id,
    }))
    .await
    .map_err(|e| format!("{label}: submit close failed: {e}"))?;
    wait_for_isolation_snapshot(conn, close_id, label, |state| {
        matches!(state.activity, ActivityState::Closed { .. })
    })
    .await
}

/// Ensures background `RoomEventCache` backfillers (open Activity unread
/// resolution and automatic search history crawling) cannot close the synthetic
/// cache gap before `NavigateToEvent` opens the anchored view (#1634).
pub(super) async fn prepare_anchored_gap_isolation(
    conn: &mut CoreConnection,
) -> Result<AnchoredGapIsolationGuard, String> {
    close_activity_for_qa(conn, "anchored history: close activity").await?;

    Ok(AnchoredGapIsolationGuard {
        restore_search_crawler: pause_search_crawler_for_qa(conn, "anchored history").await?,
    })
}

/// Pauses this runtime's search crawler and waits for the setting. Returns the
/// settings it replaced, or `None` when the crawler was paused already.
pub(super) async fn pause_search_crawler_for_qa(
    conn: &mut CoreConnection,
    label: &str,
) -> Result<Option<SearchCrawlerSettings>, String> {
    let prior = conn.snapshot().settings.values.search_crawler.clone();
    if prior.speed == SearchCrawlerSpeed::Paused {
        return Ok(None);
    }

    let pause_id = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::UpdateSettings {
        request_id: pause_id,
        patch: SettingsPatch {
            search_crawler: Some(SearchCrawlerSettings {
                speed: SearchCrawlerSpeed::Paused,
                ..prior.clone()
            }),
            ..SettingsPatch::default()
        },
    }))
    .await
    .map_err(|e| format!("{label}: submit pause search crawler: {e}"))?;
    wait_for_isolation_snapshot(
        conn,
        pause_id,
        &format!("{label}: pause search crawler"),
        |state| state.settings.values.search_crawler.speed == SearchCrawlerSpeed::Paused,
    )
    .await?;

    Ok(Some(prior))
}

/// Fixed-vocabulary reason why an anchored gap-isolation restore failed (#1634).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum IsolationFailureReason {
    SubmitFailed,
    Timeout,
    OperationFailed,
}

impl IsolationFailureReason {
    fn token(self) -> &'static str {
        match self {
            Self::SubmitFailed => "submit_failed",
            Self::Timeout => "timeout",
            Self::OperationFailed => "operation_failed",
        }
    }
}

fn anchored_gap_isolation_restore_failure_line(reason: IsolationFailureReason) -> String {
    format!(
        "anchored_gap_isolation_restore_failed reason={}",
        reason.token()
    )
}

async fn restore_anchored_gap_isolation_with_reason(
    conn: &mut CoreConnection,
    guard: AnchoredGapIsolationGuard,
) -> Result<(), (IsolationFailureReason, String)> {
    let Some(prior) = guard.restore_search_crawler else {
        return Ok(());
    };
    let restore_id = conn.next_request_id();
    conn.command(CoreCommand::App(AppCommand::UpdateSettings {
        request_id: restore_id,
        patch: SettingsPatch {
            search_crawler: Some(prior.clone()),
            ..SettingsPatch::default()
        },
    }))
    .await
    .map_err(|e| {
        (
            IsolationFailureReason::SubmitFailed,
            format!("anchored history: submit restore search crawler: {e}"),
        )
    })?;
    wait_for_isolation_snapshot_with_reason(
        conn,
        restore_id,
        "anchored history: restore search crawler",
        |state| state.settings.values.search_crawler == prior,
    )
    .await
}

/// Restores settings paused by [`prepare_anchored_gap_isolation`].
#[cfg(test)]
async fn restore_anchored_gap_isolation(
    conn: &mut CoreConnection,
    guard: AnchoredGapIsolationGuard,
) -> Result<(), String> {
    restore_anchored_gap_isolation_with_reason(conn, guard)
        .await
        .map_err(|(_, message)| message)
}

/// Restores settings paused by [`prepare_anchored_gap_isolation`] regardless of
/// whether the guarded anchored stage succeeded, preserving the stage's
/// original error if both fail (#1634). When the restore itself fails, emits a
/// closed-shape stderr line so the secondary failure is not dropped silently.
pub(super) async fn finish_anchored_gap_isolation<T>(
    conn: &mut CoreConnection,
    guard: AnchoredGapIsolationGuard,
    outcome: Result<T, String>,
) -> Result<T, String> {
    finish_anchored_gap_isolation_with_diagnostic(conn, guard, outcome, |line| {
        eprintln!("{line}");
    })
    .await
}

async fn finish_anchored_gap_isolation_with_diagnostic<T>(
    conn: &mut CoreConnection,
    guard: AnchoredGapIsolationGuard,
    outcome: Result<T, String>,
    on_restore_failure: impl FnOnce(&str),
) -> Result<T, String> {
    let restore = restore_anchored_gap_isolation_with_reason(conn, guard).await;
    if let Err((reason, _)) = &restore {
        on_restore_failure(&anchored_gap_isolation_restore_failure_line(*reason));
    }
    match outcome {
        Ok(value) => {
            restore.map_err(|(_, error)| error)?;
            Ok(value)
        }
        Err(error) => Err(error),
    }
}

async fn wait_for_isolation_snapshot(
    conn: &mut CoreConnection,
    request_id: crate::RequestId,
    label: &str,
    predicate: impl Fn(&crate::AppState) -> bool,
) -> Result<(), String> {
    wait_for_isolation_snapshot_with_reason(conn, request_id, label, predicate)
        .await
        .map_err(|(_, message)| message)
}

async fn wait_for_isolation_snapshot_with_reason(
    conn: &mut CoreConnection,
    request_id: crate::RequestId,
    label: &str,
    predicate: impl Fn(&crate::AppState) -> bool,
) -> Result<(), (IsolationFailureReason, String)> {
    let deadline = tokio::time::Instant::now() + EVENT_TIMEOUT;
    loop {
        if predicate(&conn.snapshot()) {
            return Ok(());
        }
        match tokio::time::timeout_at(deadline, conn.recv_event()).await {
            Err(_) => {
                return Err((
                    IsolationFailureReason::Timeout,
                    format!("{label}: timed out"),
                ));
            }
            Ok(Ok(CoreEvent::OperationFailed {
                request_id: id,
                failure,
            })) if id == request_id => {
                return Err((
                    IsolationFailureReason::OperationFailed,
                    format!("{label}: failed: {failure:?}"),
                ));
            }
            Ok(Ok(_)) | Ok(Err(_)) => {}
        }
    }
}

/// More newer events than Core's foreground gap repair back-fills
/// (`FOREGROUND_LIVE_TAIL_LIMIT`, 128): a smaller batch is repaired on resume,
/// even with the live timeline released, and the anchored view then opens on a
/// gap-free room. It also exceeds one SDK `/context` page (20 events). Rows the
/// resumed sync delivers add to that back-fill, so the batch needs a wide margin
/// over 128: at 130 a couple of synced rows closed the gap and the premise
/// assertions refused intermittently (#1634, #1636).
const NEWER_HISTORY_MESSAGES: usize = 200;
pub(super) const PAGE_EVENTS: u16 = 20;
/// The forward view crosses both seeded batches (2 x 200 rows) in 20-event pages.
const MAX_PAGES: usize = 48;
/// The backward jump target: its `/context` page holds about ten earlier
/// events, so the first seeded message is out of reach without paginating.
pub(super) const BACKWARD_ANCHOR_INDEX: usize = NEWER_HISTORY_MESSAGES - 5;
/// The seeded history (200 rows) and anchor (`N - 5`) place `seeded[0]` well
/// beyond one `PAGE_EVENTS` (20) backward page, so reaching it must cross at
/// least two accepted backward pages (#2297).
pub(super) const MIN_BACKWARD_ACCEPTED_PAGES: usize = 2;

/// Proof returned by [`paginate_anchored_backward_to`] establishing that real
/// backward pagination pages — not the initial seeded projection or a
/// pre-pagination background update — fetched and added the target row
/// (#1675, #2297).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct AnchoredBackwardProof {
    /// Total pagination loop attempts (accepted + declined).
    pub(super) attempts: usize,
    /// Pages where Core entered `PaginationState::Paginating` for the request.
    pub(super) accepted_pages: usize,
    /// Pages Core declined immediately (`Idle` without `Paginating`, e.g. gap repair).
    pub(super) declined_pages: usize,
    /// Rows added by backward `PushFront`/`Insert` diffs after pagination began.
    pub(super) prepended_rows: usize,
    /// 1-based accepted backward page index during/after which the target row
    /// was added by `PushFront`/`Insert`.
    pub(super) target_origin_page: usize,
}

/// One seeded message: its body and its event id.
pub(super) struct SeededMessage {
    pub(super) body: String,
    pub(super) event_id: String,
}

/// Sends newer history after the jump target, oldest first. Each anchored view
/// needs its own batch: paginating a view fills the room cache gap the next
/// view would start from. `batch` is a clean token (`backward`, `forward`: no
/// spaces) that keeps the bodies and transaction ids of batches distinct.
pub(super) async fn seed_newer_history(
    conn: &mut CoreConnection,
    key: &TimelineKey,
    batch: &str,
) -> Result<Vec<SeededMessage>, String> {
    let mut seeded = Vec::with_capacity(NEWER_HISTORY_MESSAGES);
    for index in 0..NEWER_HISTORY_MESSAGES {
        let body = format!("Anchored forward QA {batch} message {index}");
        let request_id = conn.next_request_id();
        conn.command(CoreCommand::Timeline(TimelineCommand::SendText {
            request_id,
            key: key.clone(),
            transaction_id: format!("qa-anchored-{batch}-txn-{index}"),
            document: ComposerDocument::from_plain_text(body.clone()),
        }))
        .await
        .map_err(|e| format!("submit anchored {batch} message {index}: {e}"))?;
        let (_, event_id) = wait_for_send_completed_with_stall(
            conn,
            request_id,
            key,
            &format!("anchored {batch} message {index}"),
            |reason| {
                eprintln!(
                    "{}",
                    anchored_seed_stall_line(batch, index, reason, &koushi_diagnostics::snapshot())
                );
            },
        )
        .await?;
        seeded.push(SeededMessage { body, event_id });
    }
    Ok(seeded)
}

/// Subscribes the live room timeline again after the stage released it.
pub(super) async fn resubscribe_live_timeline(
    conn: &mut CoreConnection,
    live_key: &TimelineKey,
) -> Result<(), String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::Subscribe {
        request_id,
        key: live_key.clone(),
        initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
    }))
    .await
    .map_err(|e| format!("submit live timeline resubscribe: {e}"))?;
    wait_for_initial_items(
        conn,
        live_key,
        request_id,
        "anchored history: resubscribe live timeline",
    )
    .await?;
    Ok(())
}

fn diff_contains_body(diff: &TimelineDiff, body: &str) -> bool {
    let has = |item: &koushi_protocol::event::TimelineItem| item.body.as_deref() == Some(body);
    match diff {
        TimelineDiff::PushBack { item }
        | TimelineDiff::PushFront { item }
        | TimelineDiff::Insert { item, .. }
        | TimelineDiff::Set { item, .. } => has(item),
        TimelineDiff::Reset { items } => items.iter().any(has),
        _ => false,
    }
}

/// The rows an anchored timeline currently projects, rebuilt from its
/// `InitialItems` and `ItemsUpdated` stream. Forward pagination is proven by
/// the newest row being *in the projection*, not by a diff naming it during
/// one particular wait: a row delivered by `InitialItems`, by an earlier page,
/// or before the paginating loop started never shows up as a later diff.
#[derive(Default)]
pub(super) struct ProjectionMirror {
    bodies: Vec<Option<String>>,
}

impl ProjectionMirror {
    pub(super) fn reset_to(&mut self, items: &[koushi_protocol::event::TimelineItem]) {
        self.bodies = items.iter().map(|item| item.body.clone()).collect();
    }

    pub(super) fn apply(&mut self, diff: &TimelineDiff) {
        match diff {
            TimelineDiff::PushFront { item } => self.bodies.insert(0, item.body.clone()),
            TimelineDiff::PushBack { item } => self.bodies.push(item.body.clone()),
            TimelineDiff::Insert { index, item } => {
                let at = (*index).min(self.bodies.len());
                self.bodies.insert(at, item.body.clone());
            }
            TimelineDiff::Set { index, item } => {
                if let Some(slot) = self.bodies.get_mut(*index) {
                    *slot = item.body.clone();
                }
            }
            TimelineDiff::Remove { index } => {
                if *index < self.bodies.len() {
                    self.bodies.remove(*index);
                }
            }
            TimelineDiff::Truncate { length } => self.bodies.truncate(*length),
            TimelineDiff::Clear => self.bodies.clear(),
            TimelineDiff::Reset { items } => self.reset_to(items),
        }
    }

    pub(super) fn contains(&self, body: &str) -> bool {
        self.bodies.iter().any(|row| row.as_deref() == Some(body))
    }
}

/// What a paginating wait has observed of the anchored projection.
struct Observed<'a> {
    direction: PaginationDirection,
    body: &'a str,
    mirror: ProjectionMirror,
    projected: bool,
    /// Accepted pages (`PaginationState::Paginating` seen) so far.
    accepted_pages: usize,
    /// Rows added by backward `PushFront` / `Insert` diffs after pagination began.
    prepended_rows: usize,
    /// 1-based accepted page index during/after which a backward page diff
    /// first added `body` (`PushFront` / `Insert`).
    target_origin_page: Option<usize>,
    /// Whether `body` entered the backward projection before any accepted
    /// backward page began paginating (e.g. during a gap-repair decline wait).
    contaminated_before_pagination: bool,
}

impl<'a> Observed<'a> {
    fn new(direction: PaginationDirection, body: &'a str) -> Self {
        Self {
            direction,
            body,
            mirror: ProjectionMirror::default(),
            projected: false,
            accepted_pages: 0,
            prepended_rows: 0,
            target_origin_page: None,
            contaminated_before_pagination: false,
        }
    }

    /// Marks that Core accepted a `Paginate` command (`PaginationState::Paginating`).
    fn on_page_accepted(&mut self) {
        self.accepted_pages += 1;
    }

    /// Feeds one event of the anchored key; returns whether it was a
    /// projection event.
    fn observe(&mut self, event: &TimelineEvent, anchored_key: &TimelineKey) -> bool {
        match event {
            TimelineEvent::InitialItems { key, items, .. } if key == anchored_key => {
                self.reset_to(items);
            }
            TimelineEvent::ItemsUpdated { key, diffs, .. } if key == anchored_key => {
                self.apply_diffs(diffs);
            }
            _ => return false,
        }
        true
    }

    fn reset_to(&mut self, items: &[koushi_protocol::event::TimelineItem]) {
        self.mirror.reset_to(items);
        // Forward: the row being in the projection is the proof. Backward: an
        // `InitialItems` replay never proves a page added the row, and seeing
        // the target before any accepted backward page invalidates the premise.
        match self.direction {
            PaginationDirection::Forward => {
                self.projected = self.mirror.contains(self.body);
            }
            PaginationDirection::Backward => {
                if self.accepted_pages == 0 && self.mirror.contains(self.body) {
                    self.contaminated_before_pagination = true;
                }
            }
        }
    }

    fn apply_diffs(&mut self, diffs: &[TimelineDiff]) {
        for diff in diffs {
            self.mirror.apply(diff);
        }
        match self.direction {
            // Not sticky: a later Reset/Remove/Truncate/Clear that drops the
            // row must un-project it, so EndReached sees the final projection.
            PaginationDirection::Forward => self.projected = self.mirror.contains(self.body),
            PaginationDirection::Backward => {
                if self.accepted_pages == 0 {
                    // Diffs arriving before any accepted backward page (for
                    // example during a gap-repair decline wait) must never
                    // count as backward-page proof (#2297).
                    if self.mirror.contains(self.body)
                        || diffs.iter().any(|diff| diff_contains_body(diff, self.body))
                    {
                        self.contaminated_before_pagination = true;
                    }
                    return;
                }
                self.prepended_rows += diffs.iter().filter(|diff| diff_adds_row(diff)).count();
                if !self.projected && diffs.iter().any(|diff| diff_adds_body(diff, self.body)) {
                    self.projected = true;
                    self.target_origin_page = Some(self.accepted_pages);
                }
            }
        }
    }
}

/// Whether a diff adds an older row (prepend/insert), as opposed to a reset
/// that could replay the initial `/context` page.
fn diff_adds_row(diff: &TimelineDiff) -> bool {
    matches!(
        diff,
        TimelineDiff::PushFront { .. } | TimelineDiff::Insert { .. }
    )
}

/// Whether a diff adds a row carrying `body`. A backward page proves itself
/// only by adding the row, never by a reset that could replay the initial
/// `/context` page.
fn diff_adds_body(diff: &TimelineDiff, body: &str) -> bool {
    match diff {
        TimelineDiff::PushFront { item } | TimelineDiff::Insert { item, .. } => {
            item.body.as_deref() == Some(body)
        }
        _ => false,
    }
}

struct PaginateOutcome {
    attempts: usize,
    accepted_pages: usize,
    declined_pages: usize,
    prepended_rows: usize,
    target_origin_page: Option<usize>,
}

/// Paginates the anchored focused timeline backward until a real backward page
/// adds the row carrying `oldest_body`, which its initial projection does not
/// hold (#1675, #2297).
pub(super) async fn paginate_anchored_backward_to(
    conn: &mut CoreConnection,
    anchored_key: &TimelineKey,
    oldest_body: &str,
) -> Result<AnchoredBackwardProof, String> {
    let outcome = paginate_anchored(
        conn,
        anchored_key,
        PaginationDirection::Backward,
        oldest_body,
        &mut None,
    )
    .await?;
    require_backward_pagination_proof(outcome)
}

/// Verifies that the backward pagination loop actually fetched the target row
/// via accepted, multi-page backward pagination rather than passing on a
/// seeded projection or declined attempts (#2297).
fn require_backward_pagination_proof(
    outcome: PaginateOutcome,
) -> Result<AnchoredBackwardProof, String> {
    let Some(target_origin_page) = outcome.target_origin_page else {
        return Err(format!(
            "anchored backward page origin: completed without a page-origin diff for its message \
             (attempts={} accepted={} declined={} prepended_rows={})",
            outcome.attempts,
            outcome.accepted_pages,
            outcome.declined_pages,
            outcome.prepended_rows
        ));
    };
    if outcome.accepted_pages < MIN_BACKWARD_ACCEPTED_PAGES
        || target_origin_page < MIN_BACKWARD_ACCEPTED_PAGES
    {
        return Err(format!(
            "anchored backward page count: reached its message on accepted page \
             {target_origin_page} (accepted={}), expected at least {MIN_BACKWARD_ACCEPTED_PAGES} \
             (declined={} prepended_rows={})",
            outcome.accepted_pages, outcome.declined_pages, outcome.prepended_rows
        ));
    }
    if outcome.prepended_rows < MIN_BACKWARD_ACCEPTED_PAGES {
        return Err(format!(
            "anchored backward prepend: added only {} row(s), expected at least \
             {MIN_BACKWARD_ACCEPTED_PAGES} \
             (attempts={} accepted={} declined={} target_page={target_origin_page})",
            outcome.prepended_rows,
            outcome.attempts,
            outcome.accepted_pages,
            outcome.declined_pages
        ));
    }
    Ok(AnchoredBackwardProof {
        attempts: outcome.attempts,
        accepted_pages: outcome.accepted_pages,
        declined_pages: outcome.declined_pages,
        prepended_rows: outcome.prepended_rows,
        target_origin_page,
    })
}

/// Paginates the anchored focused timeline forward until `EndReached` and
/// requires the newest message to enter its projection on the way. Returns
/// the page count and any `FocusedLiveTailReached` tail seen meanwhile.
pub(super) async fn paginate_anchored_forward_to_live_end(
    conn: &mut CoreConnection,
    anchored_key: &TimelineKey,
    newest_body: &str,
) -> Result<(usize, Option<String>), String> {
    let mut live_tail = None;
    let outcome = paginate_anchored(
        conn,
        anchored_key,
        PaginationDirection::Forward,
        newest_body,
        &mut live_tail,
    )
    .await?;
    Ok((outcome.attempts, live_tail))
}

/// Forward pages run to `EndReached` and need `body` in the mirrored (seeded)
/// projection; backward pages stop once a page adds `body`, or fail at the
/// room start without it.
async fn paginate_anchored(
    conn: &mut CoreConnection,
    anchored_key: &TimelineKey,
    direction: PaginationDirection,
    body: &str,
    live_tail: &mut Option<String>,
) -> Result<PaginateOutcome, String> {
    let label = match direction {
        PaginationDirection::Forward => "forward",
        PaginationDirection::Backward => "backward",
    };
    if !matches!(anchored_key.kind, TimelineKind::Focused { .. }) {
        return Err(format!("anchored {label} pagination needs a focused key"));
    }
    let mut observed = Observed::new(direction, body);
    if direction == PaginationDirection::Forward {
        // Rows delivered before this loop (the jump wait discards its events)
        // never reappear as diffs; replay the current projection to seed.
        seed_projection(conn, anchored_key, &mut observed, live_tail).await?;
        require_unpaginated_premise(label, &observed.mirror, body)?;
    } else {
        // Backward is never seeded: a page must add the row itself. The
        // replay goes to a separate mirror that only checks the premise.
        let mut premise = Observed::new(PaginationDirection::Forward, body);
        seed_projection(conn, anchored_key, &mut premise, live_tail).await?;
        require_unpaginated_premise(label, &premise.mirror, body)?;
    }
    let mut skipped_pages = 0;
    let mut released_waits = 0;
    for page in 1..=MAX_PAGES {
        let mut paginating = false;
        let request_id = conn.next_request_id();
        conn.command(CoreCommand::Timeline(TimelineCommand::Paginate {
            request_id,
            key: anchored_key.clone(),
            direction,
            event_count: PAGE_EVENTS,
        }))
        .await
        .map_err(|e| format!("submit anchored {label} page {page}: {e}"))?;
        let state = tokio::time::timeout(EVENT_TIMEOUT, async {
            loop {
                match conn.recv_event().await {
                    Ok(CoreEvent::Timeline(event)) if observed.observe(&event, anchored_key) => {
                        if direction == PaginationDirection::Backward
                            && observed.contaminated_before_pagination
                        {
                            return Err(
                                "anchored backward premise: target entered the projection before \
                                 any accepted backward page, so pagination is not measured"
                                    .to_owned(),
                            );
                        }
                    }
                    Ok(CoreEvent::Timeline(TimelineEvent::FocusedLiveTailReached {
                        key,
                        tail_event_id,
                        ..
                    })) if &key == anchored_key => *live_tail = Some(tail_event_id),
                    Ok(CoreEvent::Timeline(TimelineEvent::PaginationStateChanged {
                        request_id: Some(id),
                        key,
                        direction: event_direction,
                        state,
                        ..
                    })) if id == request_id
                        && &key == anchored_key
                        && event_direction == direction =>
                    {
                        if state == PaginationState::Paginating {
                            if !paginating {
                                paginating = true;
                                observed.on_page_accepted();
                            }
                        } else {
                            return Ok(state);
                        }
                    }
                    Ok(CoreEvent::OperationFailed {
                        request_id: id,
                        failure,
                    }) if id == request_id => {
                        return Err(format!("anchored {label} page {page} failed: {failure:?}"));
                    }
                    Ok(_) => {}
                    Err(error) => {
                        return Err(format!("anchored {label} page {page}: stream: {error:?}"));
                    }
                }
            }
        })
        .await
        .map_err(|_| format!("anchored {label} page {page}: timed out"))??;
        if direction == PaginationDirection::Backward && observed.contaminated_before_pagination {
            return Err(
                "anchored backward premise: target entered the projection before any \
                 accepted backward page, so pagination is not measured"
                    .to_owned(),
            );
        }
        match state {
            PaginationState::EndReached => {
                if direction == PaginationDirection::Backward && observed.accepted_pages == 0 {
                    return Err(format!(
                        "anchored {label} accepted pages: reached the end without any accepted page"
                    ));
                }
                // The final page's diffs may follow the terminal event.
                if !observed.projected {
                    wait_for_projection(conn, anchored_key, &mut observed, label, live_tail)
                        .await?;
                }
                println!("anchored_{label}_declined_pages={skipped_pages}");
                return Ok(PaginateOutcome {
                    attempts: page,
                    accepted_pages: observed.accepted_pages,
                    declined_pages: skipped_pages,
                    prepended_rows: observed.prepended_rows,
                    target_origin_page: observed.target_origin_page,
                });
            }
            PaginationState::Idle
                if paginating
                    && direction == PaginationDirection::Backward
                    && observed.projected =>
            {
                println!("anchored_{label}_declined_pages={skipped_pages}");
                return Ok(PaginateOutcome {
                    attempts: page,
                    accepted_pages: observed.accepted_pages,
                    declined_pages: skipped_pages,
                    prepended_rows: observed.prepended_rows,
                    target_origin_page: observed.target_origin_page,
                });
            }
            // An Idle terminal without Paginating is Core declining the page
            // while gap repair owns the timeline; retry after its release.
            PaginationState::Idle if !paginating => {
                skipped_pages += 1;
                if wait_for_gap_repair_release(conn, anchored_key, &mut observed, live_tail).await {
                    released_waits += 1;
                }
                if direction == PaginationDirection::Backward
                    && observed.contaminated_before_pagination
                {
                    return Err(
                        "anchored backward premise: target entered the projection before any \
                         accepted backward page, so pagination is not measured"
                            .to_owned(),
                    );
                }
            }
            PaginationState::Idle => {}
            other => return Err(format!("anchored {label} page {page}: {other:?}")),
        }
    }
    Err(format!(
        "anchored {label} pagination did not finish in {MAX_PAGES} pages \
         (skipped={skipped_pages} accepted={} prepended_rows={} \
          released={released_waits} projected={})",
        observed.accepted_pages, observed.prepended_rows, observed.projected
    ))
}

/// The stage measures pagination only if the anchored view opens without
/// `body`. If the jump's window already holds it (for example a jump into a
/// gap-free run of the room cache, #2043), no page can prove anything, so the
/// setup is wrong rather than the client: fail before paginating.
pub(super) fn require_unpaginated_premise(
    label: &str,
    initial: &ProjectionMirror,
    body: &str,
) -> Result<(), String> {
    if initial.contains(body) {
        return Err(format!(
            "anchored {label} premise: the anchored view opened with its message \
             before any page, so pagination is not measured"
        ));
    }
    println!("anchored_{label}_premise=unpaginated");
    Ok(())
}

/// Replays the anchored key's current projection into `observed`, so rows
/// delivered before pagination started count.
async fn seed_projection(
    conn: &mut CoreConnection,
    anchored_key: &TimelineKey,
    observed: &mut Observed<'_>,
    live_tail: &mut Option<String>,
) -> Result<(), String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
        request_id,
        key: anchored_key.clone(),
        replay_existing: true,
    }))
    .await
    .map_err(|e| format!("submit anchored projection replay: {e}"))?;
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            match conn.recv_event().await {
                Ok(CoreEvent::Timeline(event)) if observed.observe(&event, anchored_key) => {
                    if matches!(event, TimelineEvent::InitialItems { .. }) {
                        return Ok(());
                    }
                }
                Ok(CoreEvent::Timeline(TimelineEvent::FocusedLiveTailReached {
                    key,
                    tail_event_id,
                    ..
                })) if &key == anchored_key => *live_tail = Some(tail_event_id),
                Ok(CoreEvent::OperationFailed {
                    request_id: id,
                    failure,
                }) if id == request_id => {
                    return Err(format!("anchored projection replay failed: {failure:?}"));
                }
                Ok(_) => {}
                Err(error) => return Err(format!("anchored projection replay: stream: {error:?}")),
            }
        }
    })
    .await
    .map_err(|_| "anchored projection replay: no InitialItems".to_owned())?
}

async fn wait_for_projection(
    conn: &mut CoreConnection,
    anchored_key: &TimelineKey,
    observed: &mut Observed<'_>,
    label: &str,
    live_tail: &mut Option<String>,
) -> Result<(), String> {
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            match conn.recv_event().await {
                Ok(CoreEvent::Timeline(event)) if observed.observe(&event, anchored_key) => {
                    if observed.projected {
                        return Ok(());
                    }
                }
                Ok(CoreEvent::Timeline(TimelineEvent::FocusedLiveTailReached {
                    key,
                    tail_event_id,
                    ..
                })) if &key == anchored_key => *live_tail = Some(tail_event_id),
                Ok(_) => {}
                Err(error) => return Err(format!("anchored {label} end: stream: {error:?}")),
            }
        }
    })
    .await
    .map_err(|_| format!("anchored {label} pagination reached the end without its message"))?
}

/// Returns whether gap repair reported its release before the timeout. An
/// earlier accepted page's diffs can arrive meanwhile; they still count.
async fn wait_for_gap_repair_release(
    conn: &mut CoreConnection,
    anchored_key: &TimelineKey,
    observed: &mut Observed<'_>,
    live_tail: &mut Option<String>,
) -> bool {
    tokio::time::timeout(EVENT_TIMEOUT, async {
        loop {
            match conn.recv_event().await {
                Ok(CoreEvent::Timeline(TimelineEvent::GapRepairReleased { key, .. }))
                    if &key == anchored_key =>
                {
                    return true;
                }
                Ok(CoreEvent::Timeline(event)) if observed.observe(&event, anchored_key) => {
                    if observed.contaminated_before_pagination {
                        return false;
                    }
                }
                Ok(CoreEvent::Timeline(TimelineEvent::FocusedLiveTailReached {
                    key,
                    tail_event_id,
                    ..
                })) if &key == anchored_key => *live_tail = Some(tail_event_id),
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    })
    .await
    .unwrap_or(false)
}

/// #1676: Core reports that the anchored view reached the live tail once its
/// projection holds the newest message, and a live message sent afterwards
/// neither moves that tail nor closes the anchored view. The renderer, not
/// Core, decides when to return to live.
pub(super) async fn confirm_anchored_live_tail(
    conn: &mut CoreConnection,
    anchored_key: &TimelineKey,
    live_key: &TimelineKey,
    newest_event_id: &str,
    seen_tail: Option<String>,
) -> Result<(), String> {
    let tail = match seen_tail {
        Some(tail) => tail,
        None => tokio::time::timeout(EVENT_TIMEOUT, async {
            loop {
                match conn.recv_event().await {
                    Ok(CoreEvent::Timeline(TimelineEvent::FocusedLiveTailReached {
                        key,
                        tail_event_id,
                        ..
                    })) if &key == anchored_key => return Ok(tail_event_id),
                    Ok(_) => {}
                    Err(error) => return Err(format!("anchored live tail: stream: {error:?}")),
                }
            }
        })
        .await
        .map_err(|_| "anchored live tail: Core never reported the live tail".to_owned())??,
    };
    if tail != newest_event_id {
        return Err(
            "anchored live tail: Core reported a tail other than the newest message".into(),
        );
    }

    let body = "Anchored live tail QA message".to_owned();
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::SendText {
        request_id,
        key: live_key.clone(),
        transaction_id: "qa-anchored-live-tail-txn".to_owned(),
        document: ComposerDocument::from_plain_text(body.clone()),
    }))
    .await
    .map_err(|e| format!("submit anchored live tail message: {e}"))?;
    let mut sent = false;
    let mut live_projected = false;
    tokio::time::timeout(EVENT_TIMEOUT, async {
        while !(sent && live_projected) {
            match conn.recv_event().await {
                Ok(CoreEvent::Timeline(TimelineEvent::SendCompleted {
                    request_id: id, ..
                })) if id == request_id => sent = true,
                Ok(CoreEvent::OperationFailed {
                    request_id: id,
                    failure,
                }) if id == request_id => {
                    return Err(format!("anchored live tail message failed: {failure:?}"));
                }
                Ok(CoreEvent::Timeline(TimelineEvent::ItemsUpdated { key, diffs, .. }))
                    if &key == live_key =>
                {
                    live_projected |= diffs.iter().any(|diff| diff_contains_body(diff, &body));
                }
                Ok(CoreEvent::Timeline(TimelineEvent::FocusedLiveTailReached {
                    key,
                    tail_event_id,
                    ..
                })) if &key == anchored_key && tail_event_id != tail => {
                    return Err("anchored live tail moved after a live message".to_owned());
                }
                Ok(_) => {}
                Err(error) => {
                    return Err(format!("anchored live tail message: stream: {error:?}"));
                }
            }
        }
        Ok(())
    })
    .await
    .map_err(|_| {
        "anchored live tail: the live message never reached the live timeline".to_owned()
    })??;
    if conn.snapshot().navigation.main_timeline_anchor.is_none() {
        return Err("anchored live tail: Core closed the anchored view on its own".to_owned());
    }
    confirm_live_tail_replay(conn, anchored_key, &tail).await
}

/// A subscriber replay re-delivers the latch right after its `InitialItems`,
/// fenced by the same actor and timeline generation the renderer accepts.
async fn confirm_live_tail_replay(
    conn: &mut CoreConnection,
    anchored_key: &TimelineKey,
    tail: &str,
) -> Result<(), String> {
    let request_id = conn.next_request_id();
    conn.command(CoreCommand::Timeline(TimelineCommand::EnsureSubscribed {
        request_id,
        key: anchored_key.clone(),
        replay_existing: true,
    }))
    .await
    .map_err(|e| format!("submit anchored live tail replay: {e}"))?;
    tokio::time::timeout(EVENT_TIMEOUT, async {
        let mut replayed = None;
        loop {
            match conn.recv_event().await {
                Ok(CoreEvent::Timeline(TimelineEvent::InitialItems {
                    key,
                    actor_generation,
                    generation,
                    ..
                })) if &key == anchored_key => replayed = Some((actor_generation, generation)),
                Ok(CoreEvent::Timeline(TimelineEvent::FocusedLiveTailReached {
                    key,
                    actor_generation,
                    generation,
                    tail_event_id,
                })) if &key == anchored_key => {
                    return match replayed {
                        Some(fence)
                            if fence == (actor_generation, generation) && tail_event_id == tail =>
                        {
                            Ok(())
                        }
                        Some(_) => Err("anchored live tail replay: wrong fence or tail".to_owned()),
                        None => {
                            Err("anchored live tail replay: report before InitialItems".to_owned())
                        }
                    };
                }
                Ok(CoreEvent::OperationFailed {
                    request_id: id,
                    failure,
                }) if id == request_id => {
                    return Err(format!("anchored live tail replay failed: {failure:?}"));
                }
                Ok(_) => {}
                Err(error) => return Err(format!("anchored live tail replay: stream: {error:?}")),
            }
        }
    })
    .await
    .map_err(|_| "anchored live tail replay: no re-delivered report".to_owned())?
}

#[cfg(test)]
#[path = "anchored_history_tests.rs"]
mod tests;
