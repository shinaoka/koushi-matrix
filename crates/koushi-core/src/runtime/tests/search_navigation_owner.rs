//! #1465: a main-pane Search navigation keeps its completion owner while a
//! renderer recovery/replay `Subscribe` for the same focused key arrives
//! during the focused build. #1796: a repeat navigation to the event an
//! installed focused actor already shows settles from that actor's replay
//! instead of waiting for the event-navigation deadline. AppActor runs against
//! a real (sessionless) TimelineManager whose focused builds are held at the
//! SDK boundary. All identifiers are synthetic.

use super::*;
use crate::timeline::{GatedFocusedBuildManager, TimelineMessage};
use koushi_state::{EventNavigationFailureKind, EventNavigationSource, EventNavigationState};

const ROOM: &str = "!search-owner-room:example.invalid";
const EVENT: &str = "$search-owner-target:example.invalid";
const USER: &str = "@synthetic:example.invalid";
const PREVIOUS_ROOM: &str = "!search-owner-previous:example.invalid";
const OTHER_ROOM: &str = "!search-owner-other:example.invalid";
const SPACE: &str = "!search-owner-space:example.invalid";
const SPACE_ROOM: &str = "!search-owner-space-room:example.invalid";

fn request(sequence: u64) -> RequestId {
    RequestId {
        connection_id: RuntimeConnectionId(1465),
        sequence,
    }
}

fn focused_key() -> TimelineKey {
    TimelineKey {
        account_key: AccountKey(USER.to_owned()),
        kind: TimelineKind::Focused {
            room_id: ROOM.to_owned(),
            event_id: EVENT.to_owned(),
        },
    }
}

fn selected_room_state() -> AppState {
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: USER.to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        rooms: vec![unread_diagnostic_room(ROOM)].into(),
        ..AppState::default()
    };
    reduce(
        &mut state,
        AppAction::SelectRoom {
            room_id: ROOM.to_owned(),
        },
    );
    state
}

struct Harness {
    command_tx: mpsc::Sender<CoreCommandEnvelope>,
    event_rx: broadcast::Receiver<CoreEvent>,
    snapshot_rx: watch::Receiver<VersionedAppStateSnapshot>,
    focused_projection_tx: mpsc::UnboundedSender<FocusedProjectionCommitted>,
    manager: GatedFocusedBuildManager,
    /// Request id of every timeline command after the manager accepted it.
    forwarded_rx: mpsc::UnboundedReceiver<RequestId>,
    store: StoreActor,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    _data_dir: tempfile::TempDir,
    _cred_dir: tempfile::TempDir,
}

impl Drop for Harness {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

fn timeline_command_request_id(command: &koushi_protocol::command::TimelineCommand) -> RequestId {
    match command {
        koushi_protocol::command::TimelineCommand::Subscribe { request_id, .. }
        | koushi_protocol::command::TimelineCommand::Unsubscribe { request_id, .. } => *request_id,
        _ => request(0),
    }
}

fn start() -> Harness {
    start_with(selected_room_state())
}

/// A session whose rooms and Spaces are the given fixture, with `selected` open.
fn state_with(
    rooms: Vec<koushi_state::RoomSummary>,
    spaces: Vec<koushi_state::SpaceSummary>,
    selected: Option<&str>,
) -> AppState {
    let mut state = AppState {
        session: SessionState::Ready(SessionInfo {
            homeserver: "https://example.invalid".to_owned(),
            user_id: USER.to_owned(),
            device_id: "SYNTHETIC".to_owned(),
            authentication_method: koushi_state::SessionAuthenticationMethod::Unknown,
        }),
        rooms: rooms.into(),
        spaces,
        ..AppState::default()
    };
    if let Some(room_id) = selected {
        reduce(
            &mut state,
            AppAction::SelectRoom {
                room_id: room_id.to_owned(),
            },
        );
    }
    state
}

fn start_with(state: AppState) -> Harness {
    let data_dir = tempfile::tempdir().expect("runtime data directory");
    let cred_dir = tempfile::tempdir().expect("credential directory");
    let store = crate::store::test_support::file_store_actor(&data_dir, &cred_dir);
    let (
        mut actor,
        command_tx,
        action_tx,
        mut account_rx,
        event_rx,
        snapshot_rx,
        navigation_projection_rx,
        _event_navigation_prepared_tx,
        focused_projection_tx,
    ) = app_actor_event_navigation_fixture(data_dir.path(), state);
    actor.composer_draft_store_actor = store.clone();
    let mut manager = crate::timeline::spawn_gated_focused_build_manager(
        navigation_projection_rx,
        focused_projection_tx.clone(),
    );
    let mut manager_actions = std::mem::replace(&mut manager.action_rx, mpsc::channel(1).1);
    let msg_tx = manager.msg_tx();
    let (forwarded_tx, forwarded_rx) = mpsc::unbounded_channel();
    // Stand-in AccountActor: forwards timeline commands to the manager and
    // locates the target event.
    let account = tokio::spawn(async move {
        while let Some(message) = account_rx.recv().await {
            let command = match message {
                AccountMessage::FindCachedRoomEvent { response_tx, .. } => {
                    let _ = response_tx.send(crate::account::RoomEventLookupResult::Located {
                        thread_root_event_id: None,
                    });
                    continue;
                }
                AccountMessage::TimelineCommand(command)
                | AccountMessage::TimelineCommandWithComposerFormatting { command, .. } => command,
                _ => continue,
            };
            let request_id = timeline_command_request_id(&command);
            if msg_tx
                .send(TimelineMessage::Command(command))
                .await
                .is_err()
            {
                return;
            }
            let _ = forwarded_tx.send(request_id);
        }
    });
    // Manager actions reach the reducer through AppActor, as in production.
    let actions = tokio::spawn(async move {
        while let Some(batch) = manager_actions.recv().await {
            if action_tx.send(batch).await.is_err() {
                return;
            }
        }
    });
    let actor_task = tokio::spawn(async move {
        let _ = actor.run().await;
    });
    Harness {
        command_tx,
        event_rx,
        snapshot_rx,
        focused_projection_tx,
        manager,
        forwarded_rx,
        store,
        tasks: vec![account, actions, actor_task],
        _data_dir: data_dir,
        _cred_dir: cred_dir,
    }
}

impl Harness {
    async fn navigate(&mut self, request_id: RequestId) {
        self.navigate_from(EventNavigationSource::Search, request_id)
            .await;
    }

    async fn navigate_from(&mut self, source: EventNavigationSource, request_id: RequestId) {
        self.navigate_in(ROOM, source, request_id).await;
    }

    async fn navigate_in(
        &mut self,
        room_id: &str,
        source: EventNavigationSource,
        request_id: RequestId,
    ) {
        use koushi_protocol::command::EventNavigationMissingTargetPolicy as Policy;
        let missing_target_policy = match source {
            EventNavigationSource::Activity | EventNavigationSource::Search => Policy::LiveFallback,
            EventNavigationSource::Pinned
            | EventNavigationSource::Notification
            | EventNavigationSource::ReplyQuote => Policy::Fail,
        };
        self.command_tx
            .send(CoreCommandEnvelope::Public {
                command: CoreCommand::App(AppCommand::NavigateToEvent {
                    request_id,
                    room_id: room_id.to_owned(),
                    event_id: EVENT.to_owned(),
                    source,
                    missing_target_policy,
                }),
                composer_permit: None,
                admission: None,
            })
            .await
            .expect("navigation command");
        self.wait_forwarded(request_id).await;
    }

    /// The pending banner's cancel: the existing `CloseFocusedContext` command.
    async fn close_focused_context(&mut self, request_id: RequestId) {
        self.command_tx
            .send(CoreCommandEnvelope::Public {
                command: CoreCommand::App(AppCommand::CloseFocusedContext { request_id }),
                composer_permit: None,
                admission: None,
            })
            .await
            .expect("close focused context command");
    }

    async fn select_room_list_filter(
        &mut self,
        request_id: RequestId,
        filter: koushi_state::RoomListFilter,
    ) {
        self.command_tx
            .send(CoreCommandEnvelope::Public {
                command: CoreCommand::App(AppCommand::SelectRoomListFilter { request_id, filter }),
                composer_permit: None,
                admission: None,
            })
            .await
            .expect("select room list filter command");
    }

    /// The close is complete once its request-correlated `Committed` is
    /// published, which follows the restore and the close. Returns the selection
    /// of every published navigation slice, so a half-applied restore is visible
    /// (#1850).
    async fn wait_for_close_committed(
        &mut self,
        request_id: RequestId,
    ) -> Vec<(Option<String>, Option<String>)> {
        self.wait_for_close_committed_with_filters(request_id)
            .await
            .0
    }

    /// Same as `wait_for_close_committed`, also returning every published
    /// `room_list.active_filter` slice so a transient filter switch is visible.
    async fn wait_for_close_committed_with_filters(
        &mut self,
        request_id: RequestId,
    ) -> (
        Vec<(Option<String>, Option<String>)>,
        Vec<koushi_state::RoomListFilter>,
    ) {
        let mut published = Vec::new();
        let mut published_filters = Vec::new();
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                match self.event_rx.recv().await {
                    Ok(CoreEvent::StateDelta(delta)) => {
                        if let Some(navigation) = delta.changed.navigation.as_ref() {
                            published.push((
                                navigation.active_space_id.clone(),
                                navigation.active_room_id.clone(),
                            ));
                        }
                        if let Some(room_list) = delta.changed.room_list.as_ref() {
                            published_filters.push(room_list.active_filter);
                        }
                    }
                    Ok(CoreEvent::IntentLifecycle {
                        request_id: committed,
                        outcome: IntentOutcome::Committed,
                        ..
                    }) if committed == request_id => return,
                    Ok(_) => {}
                    // A dropped event would leave a gap in `published`, so the
                    // recording could not prove that a half-applied selection was
                    // never published.
                    Err(broadcast::error::RecvError::Lagged(count)) => {
                        panic!("event stream lagged by {count}; the recording is incomplete")
                    }
                    Err(error) => panic!("event stream closed: {error:?}"),
                }
            }
        })
        .await
        .expect("the close must publish its committed outcome");
        (published, published_filters)
    }

    /// The renderer's recovery `ensure_timeline_subscribed` for the same key.
    async fn renderer_subscribe(&mut self, request_id: RequestId) {
        self.command_tx
            .send(CoreCommandEnvelope::Public {
                command: CoreCommand::Timeline(
                    koushi_protocol::command::TimelineCommand::Subscribe {
                        request_id,
                        key: focused_key(),
                        initial_backfill: koushi_protocol::command::InitialBackfillPolicy::Disabled,
                    },
                ),
                composer_permit: None,
                admission: None,
            })
            .await
            .expect("renderer subscribe command");
        self.wait_forwarded(request_id).await;
    }

    /// Wait until the manager accepted `request_id`'s timeline command; a
    /// later manager probe therefore observes it as handled.
    async fn wait_forwarded(&mut self, request_id: RequestId) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while self.forwarded_rx.recv().await != Some(request_id) {}
        })
        .await
        .expect("the timeline command must reach the manager");
    }

    async fn wait_for_state(
        &mut self,
        label: &str,
        predicate: impl Fn(&AppState) -> bool,
    ) -> AppState {
        let found = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let state = self.snapshot_rx.borrow_and_update().state.clone();
                if predicate(&state) {
                    return state;
                }
                if self.snapshot_rx.changed().await.is_err() {
                    future::pending::<()>().await;
                }
            }
        })
        .await;
        match found {
            Ok(state) => state,
            Err(_) => panic!(
                "{label}; last event navigation: {:?}, anchor: {:?}",
                self.snapshot_rx.borrow().state.navigation.event_navigation,
                self.snapshot_rx
                    .borrow()
                    .state
                    .navigation
                    .main_timeline_anchor,
            ),
        }
    }

    async fn wait_anchored(&mut self) -> AppState {
        self.wait_anchored_from(EventNavigationSource::Search).await
    }

    async fn wait_anchored_from(&mut self, source: EventNavigationSource) -> AppState {
        let state = self
            .wait_for_state("search navigation must anchor", |state| {
                matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Anchored {
                        source: anchored,
                        ..
                    } if anchored == source
                )
            })
            .await;
        assert_eq!(
            state
                .navigation
                .main_timeline_anchor
                .as_ref()
                .map(|anchor| anchor.event_id.as_str()),
            Some(EVENT),
            "the selected event renders in the main timeline"
        );
        state
    }

    fn is_opening(&self) -> bool {
        matches!(
            self.snapshot_rx.borrow().state.navigation.event_navigation,
            EventNavigationState::Opening {
                source: EventNavigationSource::Search,
                ..
            }
        )
    }

    /// The event navigation must leave `Opening` at a generation newer than
    /// `superseded`; report the settled state with the (paused-clock) time it
    /// took, so a settle that comes from the navigation deadline is visible.
    async fn settle_newer_than(&mut self, superseded: u64) -> (EventNavigationState, Duration) {
        let started = tokio::time::Instant::now();
        let settled = tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                let state = self
                    .snapshot_rx
                    .borrow_and_update()
                    .state
                    .navigation
                    .event_navigation
                    .clone();
                if state.generation() > superseded
                    && !matches!(state, EventNavigationState::Opening { .. })
                {
                    return state;
                }
                if self.snapshot_rx.changed().await.is_err() {
                    future::pending::<()>().await;
                }
            }
        })
        .await
        .expect("a repeat navigation must settle");
        (settled, started.elapsed())
    }
}

/// The reported failure: request A's build is held, the renderer recovery
/// subscribe B for the same key arrives, then the build completes. Navigation
/// A must still settle and anchor instead of waiting for its deadline.
#[tokio::test]
async fn search_navigation_survives_renderer_recovery_subscribe_during_focused_build() {
    let mut harness = start();
    let key = focused_key();
    harness.navigate(request(1)).await;
    let release = harness.manager.build_started().await;
    assert!(harness.is_opening());

    harness.renderer_subscribe(request(2)).await;
    let owner_after_recovery = harness.manager.pending_owner(&key).await;
    assert!(harness.manager.no_build_started(), "the build is reused");
    // Delayed completion: the build settles well after the recovery request.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(harness.is_opening());

    release.send(Ok(())).expect("build is pending");
    harness.wait_anchored().await;
    assert!(harness.manager.installed(&key).await);
    assert_eq!(
        owner_after_recovery,
        Some(request(1)),
        "a renderer recovery subscribe must not take over the navigation owner"
    );
}

/// Fast completion: the build settles before any renderer request; a later
/// renderer replay subscribe leaves the anchored navigation untouched.
#[tokio::test]
async fn search_navigation_fast_completion_anchors_and_tolerates_a_later_replay() {
    let mut harness = start();
    let key = focused_key();
    harness.navigate(request(1)).await;
    harness
        .manager
        .build_started()
        .await
        .send(Ok(()))
        .expect("build is pending");
    harness.wait_anchored().await;

    harness.renderer_subscribe(request(2)).await;
    assert!(harness.manager.installed(&key).await);
    assert!(
        harness.manager.no_build_started(),
        "a replay never rebuilds"
    );
    harness.wait_anchored().await;
}

/// A commit correlated with the observer request is stale for navigation A
/// and must neither settle nor fail it; A's own commit still anchors.
#[tokio::test]
async fn observer_correlated_commit_is_ignored_and_the_owner_commit_anchors() {
    let mut harness = start();
    let key = focused_key();
    harness.navigate(request(1)).await;
    let release = harness.manager.build_started().await;
    harness.renderer_subscribe(request(2)).await;

    harness
        .focused_projection_tx
        .send(FocusedProjectionCommitted {
            projection_request_id: request(2),
            key: key.clone(),
            actor_generation: 1,
            timeline_generation: TimelineGeneration(0),
            item_count: 1,
            target_present: true,
            thread_root_event_id: None,
        })
        .expect("stale commit");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(harness.is_opening(), "a stale commit must not settle A");

    release.send(Ok(())).expect("build is pending");
    harness.wait_anchored().await;
}

/// Repeated selection of the same result is a genuine supersession: the new
/// navigation owns the focused build and is the one that anchors.
#[tokio::test]
async fn repeated_search_selection_of_the_same_event_supersedes_the_owner() {
    let mut harness = start();
    let key = focused_key();
    harness.navigate(request(1)).await;
    let first = harness.manager.build_started().await;
    harness.renderer_subscribe(request(2)).await;

    harness.navigate(request(3)).await;
    assert_eq!(harness.manager.pending_owner(&key).await, Some(request(3)));
    harness.renderer_subscribe(request(4)).await;
    assert_eq!(
        harness.manager.pending_owner(&key).await,
        Some(request(3)),
        "the superseding navigation keeps ownership against a recovery subscribe"
    );

    if first.is_closed() {
        // The superseded build was retired; the new owner started its own.
        harness
            .manager
            .build_started()
            .await
            .send(Ok(()))
            .expect("replacement build is pending");
    } else {
        first.send(Ok(())).expect("build is pending");
    }
    harness.wait_anchored().await;
}

/// A failed focused build settles navigation A even when an observer
/// subscribe coalesced into it.
#[tokio::test]
async fn focused_build_failure_settles_search_navigation_with_an_observer() {
    let mut harness = start();
    harness.navigate(request(1)).await;
    let release = harness.manager.build_started().await;
    harness.renderer_subscribe(request(2)).await;

    release
        .send(Err(koushi_protocol::failure::TimelineFailureKind::Sdk))
        .expect("build is pending");
    harness
        .wait_for_state("search navigation must fail", |state| {
            matches!(
                state.navigation.event_navigation,
                EventNavigationState::Failed {
                    source: EventNavigationSource::Search,
                    failure_kind: EventNavigationFailureKind::Timeline,
                    ..
                }
            )
        })
        .await;
}

/// A focused build that never completes reaches the bounded build deadline
/// and settles navigation A as failed.
#[tokio::test(start_paused = true)]
async fn blocked_focused_build_with_an_observer_settles_at_the_deadline() {
    let mut harness = start();
    harness.navigate(request(1)).await;
    let _held = harness.manager.build_started().await;
    harness.renderer_subscribe(request(2)).await;

    // #1848: the focused budget (30 s) must settle this, before the 45 s
    // backstop could be what fails it.
    let failed = tokio::time::timeout(Duration::from_secs(40), async {
        loop {
            if matches!(
                harness
                    .snapshot_rx
                    .borrow_and_update()
                    .state
                    .navigation
                    .event_navigation,
                EventNavigationState::Failed {
                    source: EventNavigationSource::Search,
                    ..
                }
            ) {
                return;
            }
            if harness.snapshot_rx.changed().await.is_err() {
                future::pending::<()>().await;
            }
        }
    })
    .await;
    assert!(failed.is_ok(), "a blocked build must settle navigation A");
}

/// #1796: the reported failure. A repeat navigation to the event the installed
/// focused actor already shows takes the idempotent replay path instead of
/// starting a build, so the replay must settle the repeat navigation: at once,
/// and without the repeat waiting for the 15 s event-navigation deadline and
/// failing. The pane already shows the target, so the anchor must not move.
#[tokio::test(start_paused = true)]
async fn repeat_search_navigation_to_an_anchored_event_settles_from_the_replay() {
    let mut harness = start();
    let key = focused_key();
    harness.navigate(request(1)).await;
    harness
        .manager
        .build_started()
        .await
        .send(Ok(()))
        .expect("build is pending");
    let first = harness.wait_anchored().await;
    assert!(
        harness.manager.installed(&key).await,
        "the first navigation installed the focused actor"
    );

    harness.navigate(request(3)).await;
    assert!(
        harness.manager.no_build_started(),
        "a repeat navigation reuses the installed actor"
    );
    let (settled, elapsed) = harness
        .settle_newer_than(first.navigation.event_navigation.generation())
        .await;
    assert!(
        matches!(
            settled,
            EventNavigationState::Anchored {
                source: EventNavigationSource::Search,
                ..
            }
        ),
        "the repeat navigation must anchor again; settled {settled:?} after {elapsed:?}"
    );
    assert!(
        elapsed < crate::runtime::navigation::EVENT_NAVIGATION_TIMEOUT,
        "the repeat navigation must settle from the replay, not at the deadline: {elapsed:?}"
    );
    assert_eq!(
        harness
            .snapshot_rx
            .borrow()
            .state
            .navigation
            .main_timeline_anchor
            .as_ref()
            .map(|anchor| anchor.event_id.as_str()),
        Some(EVENT),
        "the repeat navigation leaves the displayed anchor in place"
    );
}

/// A repeat click in the Pinned messages panel is the reported source. It
/// shares the prepared/replay/commit steps with Search, so it must settle the
/// same way.
#[tokio::test(start_paused = true)]
async fn repeat_pinned_navigation_to_an_anchored_event_settles_from_the_replay() {
    let mut harness = start();
    let key = focused_key();
    harness
        .navigate_from(EventNavigationSource::Pinned, request(1))
        .await;
    harness
        .manager
        .build_started()
        .await
        .send(Ok(()))
        .expect("build is pending");
    let first = harness
        .wait_anchored_from(EventNavigationSource::Pinned)
        .await;
    assert!(harness.manager.installed(&key).await, "actor retained");

    harness
        .navigate_from(EventNavigationSource::Pinned, request(3))
        .await;
    assert!(harness.manager.no_build_started(), "the actor is reused");
    let (settled, elapsed) = harness
        .settle_newer_than(first.navigation.event_navigation.generation())
        .await;
    assert!(
        matches!(
            settled,
            EventNavigationState::Anchored {
                source: EventNavigationSource::Pinned,
                ..
            }
        ),
        "the repeat pinned navigation must anchor again; settled {settled:?} after {elapsed:?}"
    );
    assert!(
        elapsed < crate::runtime::navigation::EVENT_NAVIGATION_TIMEOUT,
        "the repeat pinned navigation must settle from the replay: {elapsed:?}"
    );
}

/// The fix correlates a repeat navigation with its own replay; it must not
/// accept any projection commit for the key. A commit carrying the superseded
/// navigation's identity settles nothing. The paused clock makes the barrier
/// deterministic: the delay completes only once no work is runnable, so a
/// wrongly accepted stale commit is always observed before the assertion.
#[tokio::test(start_paused = true)]
async fn a_commit_for_the_superseded_navigation_does_not_settle_the_repeat() {
    let mut harness = start();
    let key = focused_key();
    harness.navigate(request(1)).await;
    let release = harness.manager.build_started().await;
    harness.navigate(request(3)).await;
    assert_eq!(
        harness.manager.pending_owner(&key).await,
        Some(request(3)),
        "the repeat navigation owns the projection"
    );

    harness
        .focused_projection_tx
        .send(FocusedProjectionCommitted {
            projection_request_id: request(1),
            key: key.clone(),
            actor_generation: 1,
            timeline_generation: TimelineGeneration(0),
            item_count: 1,
            target_present: true,
            thread_root_event_id: None,
        })
        .expect("stale commit");
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        harness.is_opening(),
        "a commit for the superseded navigation must not settle the repeat"
    );

    if release.is_closed() {
        harness
            .manager
            .build_started()
            .await
            .send(Ok(()))
            .expect("replacement build is pending");
    } else {
        release.send(Ok(())).expect("build is pending");
    }
    harness.wait_anchored().await;
}

/// #1848: a slow old-history build that finishes inside its budget must anchor.
/// Under the former 10 s budget and 15 s backstop it was cut at 10 s.
#[tokio::test(start_paused = true)]
async fn slow_old_history_build_within_budget_anchors_without_failure() {
    let mut harness = start();
    harness.navigate(request(1)).await;
    let release = harness.manager.build_started().await;
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_secs(20)).await;
    tokio::task::yield_now().await;
    release.send(Ok(())).expect("build is still pending");
    harness.wait_anchored().await;
}

/// #1848: the AppActor backstop must outlive the focused build it backs, plus
/// the up-to-5 s room-event cache lookup that runs before the build starts
/// (`account/routing.rs` `ROOM_EVENT_CACHE_TIMEOUT`).
#[test]
fn event_navigation_backstop_outlives_the_focused_build_budget() {
    assert!(
        crate::runtime::navigation::EVENT_NAVIGATION_TIMEOUT
            > crate::timeline::FOCUSED_TIMELINE_BUILD_TIMEOUT + Duration::from_secs(5)
    );
}

/// #1848: cancelling the pending navigation from its banner (`CloseFocusedContext`)
/// ends the wait without a failure: the held build is dropped, the owner is
/// cleared, and the superseded deadline cannot publish a failure later.
#[tokio::test(start_paused = true)]
async fn cancelling_a_pending_navigation_publishes_no_failure() {
    let mut harness = start();
    let key = focused_key();
    harness.navigate(request(1)).await;
    let release = harness.manager.build_started().await;

    harness.close_focused_context(request(2)).await;

    harness.wait_for_close_committed(request(2)).await;
    harness
        .wait_for_state("cancel must clear the pending navigation", |state| {
            matches!(
                state.navigation.event_navigation,
                EventNavigationState::Idle
            )
        })
        .await;
    assert!(
        release.is_closed(),
        "cancel must drop the held focused build"
    );
    assert_eq!(harness.manager.pending_owner(&key).await, None);

    tokio::time::advance(crate::runtime::navigation::EVENT_NAVIGATION_TIMEOUT).await;
    assert!(
        matches!(
            harness
                .snapshot_rx
                .borrow()
                .state
                .navigation
                .event_navigation,
            EventNavigationState::Idle
        ),
        "no late deadline may publish a failure after cancel"
    );
}

/// #1848: cancelling a pending navigation puts back the room it displaced, and
/// the navigation settles Idle with no failure.
#[tokio::test(start_paused = true)]
async fn cancelling_a_pending_navigation_restores_the_previous_room() {
    let mut harness = start_with(state_with(
        vec![
            unread_diagnostic_room(ROOM),
            unread_diagnostic_room(PREVIOUS_ROOM),
        ],
        Vec::new(),
        Some(PREVIOUS_ROOM),
    ));
    harness.navigate(request(1)).await;
    let release = harness.manager.build_started().await;
    harness.close_focused_context(request(2)).await;
    harness.wait_for_close_committed(request(2)).await;
    harness
        .wait_for_state("cancel must restore the previous room", |state| {
            state.navigation.active_room_id.as_deref() == Some(PREVIOUS_ROOM)
                && matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Idle
                )
        })
        .await;
    assert!(
        release.is_closed(),
        "cancel must drop the held focused build"
    );

    tokio::time::advance(crate::runtime::navigation::EVENT_NAVIGATION_TIMEOUT).await;
    let state = harness.snapshot_rx.borrow().state.clone();
    assert_eq!(
        state.navigation.active_room_id.as_deref(),
        Some(PREVIOUS_ROOM)
    );
    assert!(
        matches!(
            state.navigation.event_navigation,
            EventNavigationState::Idle
        ),
        "no late deadline may publish a failure after cancel"
    );
}

/// #1848: a superseding navigation keeps the selection the first one displaced,
/// so cancelling the second returns to the room the user had open.
#[tokio::test(start_paused = true)]
async fn cancelling_a_superseded_navigation_restores_the_original_room() {
    let mut harness = start_with(state_with(
        vec![
            unread_diagnostic_room(ROOM),
            unread_diagnostic_room(PREVIOUS_ROOM),
            unread_diagnostic_room(OTHER_ROOM),
        ],
        Vec::new(),
        Some(PREVIOUS_ROOM),
    ));
    harness.navigate(request(1)).await;
    let _first = harness.manager.build_started().await;
    harness
        .navigate_in(OTHER_ROOM, EventNavigationSource::Search, request(3))
        .await;
    let _second = harness.manager.build_started().await;
    harness.close_focused_context(request(4)).await;
    harness.wait_for_close_committed(request(4)).await;
    harness
        .wait_for_state("cancel must restore the original room", |state| {
            state.navigation.active_room_id.as_deref() == Some(PREVIOUS_ROOM)
                && matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Idle
                )
        })
        .await;
}

/// #1848: a room the user selects while a navigation is pending is the user's
/// choice; cancelling later must not roll it back.
#[tokio::test(start_paused = true)]
async fn user_room_selection_supersedes_without_rollback() {
    let mut harness = start_with(state_with(
        vec![
            unread_diagnostic_room(ROOM),
            unread_diagnostic_room(PREVIOUS_ROOM),
            unread_diagnostic_room(OTHER_ROOM),
        ],
        Vec::new(),
        Some(PREVIOUS_ROOM),
    ));
    harness.navigate(request(1)).await;
    let _held = harness.manager.build_started().await;
    harness
        .command_tx
        .send(CoreCommandEnvelope::Public {
            command: CoreCommand::Room(koushi_protocol::command::RoomCommand::SelectRoom {
                request_id: request(2),
                room_id: OTHER_ROOM.to_owned(),
            }),
            composer_permit: None,
            admission: None,
        })
        .await
        .expect("select room command");
    harness
        .wait_for_state("the user selection must settle the navigation", |state| {
            state.navigation.active_room_id.as_deref() == Some(OTHER_ROOM)
                && matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Idle
                )
        })
        .await;

    harness.close_focused_context(request(3)).await;
    harness.wait_for_close_committed(request(3)).await;
    assert_eq!(
        harness
            .snapshot_rx
            .borrow()
            .state
            .navigation
            .active_room_id
            .as_deref(),
        Some(OTHER_ROOM),
        "a later close must not roll the user's selection back"
    );
}

/// #1848: a cancel from Home returns to Home (no Space, no room).
#[tokio::test(start_paused = true)]
async fn cancelling_from_home_returns_to_home() {
    let mut harness = start_with(state_with(
        vec![unread_diagnostic_room(ROOM)],
        Vec::new(),
        None,
    ));
    harness.navigate(request(1)).await;
    let _held = harness.manager.build_started().await;
    harness.close_focused_context(request(2)).await;
    harness.wait_for_close_committed(request(2)).await;
    harness
        .wait_for_state("cancel must return to Home", |state| {
            state.navigation.active_room_id.is_none()
                && state.navigation.active_space_id.is_none()
                && matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Idle
                )
        })
        .await;
}

/// #1848: a cancel restores the Space as well as the room, so a navigation
/// that left a Space for a room outside it returns to that Space's room.
#[tokio::test(start_paused = true)]
async fn cancelling_restores_the_previous_space_and_room() {
    let mut space_room = unread_diagnostic_room(SPACE_ROOM);
    space_room.parent_space_ids = vec![SPACE.to_owned()];
    let mut harness = start_with(state_with(
        vec![space_room, unread_diagnostic_room(ROOM)],
        vec![koushi_state::SpaceSummary {
            space_id: SPACE.to_owned(),
            raw_name: None,
            display_name: "Synthetic space".to_owned(),
            avatar: None,
            join_rule: None,
            topic: None,
            child_room_ids: vec![SPACE_ROOM.to_owned()],
            parent_side_child_room_ids: vec![SPACE_ROOM.to_owned()],
            order: None,
        }],
        Some(SPACE_ROOM),
    ));
    harness.navigate(request(1)).await;
    let _held = harness.manager.build_started().await;
    harness.close_focused_context(request(2)).await;
    harness.wait_for_close_committed(request(2)).await;
    harness
        .wait_for_state("cancel must restore the Space and its room", |state| {
            state.navigation.active_space_id.as_deref() == Some(SPACE)
                && state.navigation.active_room_id.as_deref() == Some(SPACE_ROOM)
                && matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Idle
                )
        })
        .await;
}

/// A prior selection that is a Space with no open room, where the Space has an
/// eligible room the ordinary Space selection would open (#1850).
fn space_only_prior_state() -> AppState {
    let mut in_space = unread_diagnostic_room(SPACE_ROOM);
    in_space.parent_space_ids = vec![SPACE.to_owned()];
    let mut state = state_with(
        vec![in_space, unread_diagnostic_room(ROOM)],
        vec![koushi_state::SpaceSummary {
            space_id: SPACE.to_owned(),
            raw_name: None,
            display_name: "Synthetic space".to_owned(),
            avatar: None,
            join_rule: None,
            topic: None,
            child_room_ids: vec![SPACE_ROOM.to_owned()],
            parent_side_child_room_ids: vec![SPACE_ROOM.to_owned()],
            order: None,
        }],
        None,
    );
    // The open room vanished while the Space stayed selected (reducer/room.rs).
    state.navigation.active_space_id = Some(SPACE.to_owned());
    state
}

/// #1850: cancelling a navigation that displaced a Space with no open room puts
/// back the Space and leaves no room open, even though the Space has a room the
/// ordinary Space selection would open.
#[tokio::test(start_paused = true)]
async fn cancelling_a_space_only_prior_restores_the_space_without_a_room() {
    let mut harness = start_with(space_only_prior_state());

    // ROOM has no Space, so the jump leaves the Space.
    harness.navigate(request(1)).await;
    let _held = harness.manager.build_started().await;
    harness.close_focused_context(request(2)).await;
    let published = harness.wait_for_close_committed(request(2)).await;

    harness
        .wait_for_state("cancel must restore the Space with no open room", |state| {
            state.navigation.active_space_id.as_deref() == Some(SPACE)
                && state.navigation.active_room_id.is_none()
                && matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Idle
                )
        })
        .await;
    assert!(
        !published
            .iter()
            .any(|(space, room)| space.as_deref() == Some(SPACE) && room.is_some()),
        "the restore is one transition, so no published projection may show the \
         restored Space with a room still open: {published:?}"
    );
}

/// #1850: the jump stays inside the Space the user had selected with no room
/// open, so the Space needs no re-selection; the cancel must still close the
/// pending navigation's room instead of leaving the user in it.
#[tokio::test(start_paused = true)]
async fn cancelling_a_space_only_prior_in_the_same_space_clears_the_navigation_room() {
    let mut state = space_only_prior_state();
    // ROOM belongs to SPACE, so selecting it keeps the Space (#1850).
    for room in &mut state.rooms {
        if room.room_id == ROOM {
            room.parent_space_ids = vec![SPACE.to_owned()];
        }
    }
    if let Some(space) = state.spaces.first_mut() {
        space.child_room_ids.clear();
        space.child_room_ids.push(ROOM.to_owned());
        space.parent_side_child_room_ids.clear();
        space.parent_side_child_room_ids.push(ROOM.to_owned());
    }
    let mut harness = start_with(state);

    harness.navigate(request(1)).await;
    let _held = harness.manager.build_started().await;
    harness.close_focused_context(request(2)).await;
    // Only the final state is asserted: the pending navigation's own selection
    // publishes (SPACE, ROOM) as this coalesced turn's pre-publish, so a
    // published-slice pin could not tell that apart from a half-applied restore.
    // The Space-leaving test above carries that pin.
    harness
        .wait_for_state("cancel must close the pending navigation's room", |state| {
            state.navigation.active_space_id.as_deref() == Some(SPACE)
                && state.navigation.active_room_id.is_none()
                && matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Idle
                )
        })
        .await;
}

/// #1850/#1879 audit item 11: when the prior selection is a Space with no room
/// open and the pending navigation lands on a DM belonging to that same Space,
/// cancelling must keep the user's room-list filter (`Rooms`) without publishing
/// an intermediate switch to `People`, and must not leave the cancelled DM
/// recorded in memory or persisted navigation state.
#[tokio::test(start_paused = true)]
async fn cancelling_a_same_space_dm_navigation_keeps_the_prior_filter_and_space_memory() {
    let mut state = space_only_prior_state();
    for room in &mut state.rooms {
        if room.room_id == ROOM {
            room.is_dm = true;
            room.dm_space_ids = vec![SPACE.to_owned()];
        }
    }
    state.room_list.active_filter = koushi_state::RoomListFilter::Rooms;
    let session_key = crate::runtime::navigation::navigation_session_key(&state)
        .expect("ready session has navigation key");
    let prior_memory = state.navigation.last_selection_by_space_id.clone();
    let prior_legacy = state.navigation.last_room_by_space_id.clone();
    let mut harness = start_with(state);

    harness.navigate(request(1)).await;
    let _held = harness.manager.build_started().await;
    harness.close_focused_context(request(2)).await;
    let (_published, published_filters) = harness
        .wait_for_close_committed_with_filters(request(2))
        .await;

    let final_state = harness
        .wait_for_state("cancel must restore the Space with no open room", |state| {
            state.navigation.active_space_id.as_deref() == Some(SPACE)
                && state.navigation.active_room_id.is_none()
                && matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Idle
                )
        })
        .await;
    assert_eq!(
        final_state.room_list.active_filter,
        koushi_state::RoomListFilter::Rooms,
        "a same-Space cancel must keep the user's prior room-list filter"
    );
    assert!(
        published_filters
            .iter()
            .all(|filter| *filter == koushi_state::RoomListFilter::Rooms),
        "no published room-list slice may transiently switch the filter: {published_filters:?}"
    );
    assert_eq!(
        final_state
            .room_list
            .items
            .iter()
            .map(|item| item.room_id.as_str())
            .collect::<Vec<_>>(),
        vec![SPACE_ROOM],
        "the sidebar projection must show the Space's Rooms, not the cancelled DM"
    );
    assert_eq!(
        final_state.navigation.last_selection_by_space_id, prior_memory,
        "a same-Space cancel must not leave the cancelled DM in Space selection memory"
    );
    assert_eq!(
        final_state.navigation.last_room_by_space_id, prior_legacy,
        "a same-Space cancel must keep legacy Space room memory intact"
    );
    let persisted = harness
        .store
        .load_navigation(&session_key)
        .expect("persisted navigation loads cleanly");
    assert_eq!(
        persisted.last_selection_by_space_id, prior_memory,
        "persisted navigation must not retain the cancelled DM in Space selection memory"
    );
    assert_eq!(
        persisted.last_room_by_space_id, prior_legacy,
        "persisted navigation must keep legacy Space room memory intact"
    );
}

/// #1850/#1879: a superseding navigation inherits the earliest prior snapshot,
/// so cancelling restores the user's original non-default filter (`Unread`) and
/// per-Space memory even after an intermediate navigation mutated them and a
/// second navigation left the Space.
#[tokio::test(start_paused = true)]
async fn cancelling_a_superseded_navigation_restores_prior_filter_and_space_memory() {
    let mut in_space = unread_diagnostic_room(SPACE_ROOM);
    in_space.parent_space_ids = vec![SPACE.to_owned()];
    let mut dm_in_space = unread_diagnostic_room(ROOM);
    dm_in_space.is_dm = true;
    dm_in_space.dm_space_ids = vec![SPACE.to_owned()];
    let mut state = state_with(
        vec![in_space, dm_in_space, unread_diagnostic_room(OTHER_ROOM)],
        vec![koushi_state::SpaceSummary {
            space_id: SPACE.to_owned(),
            raw_name: None,
            display_name: "Synthetic space".to_owned(),
            avatar: None,
            join_rule: None,
            topic: None,
            child_room_ids: vec![SPACE_ROOM.to_owned()],
            parent_side_child_room_ids: vec![SPACE_ROOM.to_owned()],
            order: None,
        }],
        Some(SPACE_ROOM),
    );
    reduce(
        &mut state,
        AppAction::RoomListFilterSelected {
            filter: koushi_state::RoomListFilter::Unread,
        },
    );
    let session_key = crate::runtime::navigation::navigation_session_key(&state)
        .expect("ready session has navigation key");
    let prior_memory = state.navigation.last_selection_by_space_id.clone();
    let prior_legacy = state.navigation.last_room_by_space_id.clone();
    let mut harness = start_with(state);

    // First navigation opens a DM in SPACE (mutating SPACE's remembered surface to Dms).
    harness.navigate(request(1)).await;
    let _first = harness.manager.build_started().await;
    // Second navigation supersedes it and leaves SPACE for OTHER_ROOM in Home.
    harness
        .navigate_in(OTHER_ROOM, EventNavigationSource::Search, request(3))
        .await;
    let _second = harness.manager.build_started().await;

    harness.close_focused_context(request(4)).await;
    harness.wait_for_close_committed(request(4)).await;

    let final_state = harness
        .wait_for_state(
            "cancel must restore the original Space, room, filter, and memory",
            |state| {
                state.navigation.active_space_id.as_deref() == Some(SPACE)
                    && state.navigation.active_room_id.as_deref() == Some(SPACE_ROOM)
                    && matches!(
                        state.navigation.event_navigation,
                        EventNavigationState::Idle
                    )
            },
        )
        .await;
    assert_eq!(
        final_state.room_list.active_filter,
        koushi_state::RoomListFilter::Unread,
        "cancel must restore the original Unread filter"
    );
    assert_eq!(
        final_state.navigation.last_selection_by_space_id, prior_memory,
        "cancel must restore the earliest Space selection memory"
    );
    assert_eq!(
        final_state.navigation.last_room_by_space_id, prior_legacy,
        "cancel must restore the earliest legacy Space room memory"
    );
    let persisted = harness
        .store
        .load_navigation(&session_key)
        .expect("persisted navigation loads cleanly");
    assert_eq!(persisted.last_selection_by_space_id, prior_memory);
    assert_eq!(persisted.last_room_by_space_id, prior_legacy);
}

/// A room-list filter chosen by the user while an event navigation is pending
/// does not supersede the navigation and must survive a subsequent cancel/restore
/// without rolling back to the pre-navigation snapshot filter.
#[tokio::test(start_paused = true)]
async fn room_list_filter_selected_while_navigation_is_pending_survives_cancel() {
    let mut state = space_only_prior_state();
    for room in &mut state.rooms {
        if room.room_id == ROOM {
            room.is_dm = true;
            room.dm_space_ids = vec![SPACE.to_owned()];
        }
    }
    state.room_list.active_filter = koushi_state::RoomListFilter::Rooms;
    let prior_memory = state.navigation.last_selection_by_space_id.clone();
    let prior_legacy = state.navigation.last_room_by_space_id.clone();
    let mut harness = start_with(state);

    harness.navigate(request(1)).await;
    let _held = harness.manager.build_started().await;
    assert!(harness.is_opening());

    harness
        .select_room_list_filter(request(2), koushi_state::RoomListFilter::Unread)
        .await;
    let after_filter = harness
        .wait_for_state(
            "selecting a room-list filter while pending must apply it",
            |state| state.room_list.active_filter == koushi_state::RoomListFilter::Unread,
        )
        .await;
    assert!(
        matches!(
            after_filter.navigation.event_navigation,
            EventNavigationState::Opening {
                source: EventNavigationSource::Search,
                ..
            }
        ),
        "choosing a sidebar filter must keep the pending event navigation alive"
    );

    // Drain earlier deltas so `published_filters` records only the cancel/restore.
    while harness.event_rx.try_recv().is_ok() {}
    harness.close_focused_context(request(3)).await;
    let (_published, published_filters) = harness
        .wait_for_close_committed_with_filters(request(3))
        .await;

    let final_state = harness
        .wait_for_state("cancel must restore the Space with no open room", |state| {
            state.navigation.active_space_id.as_deref() == Some(SPACE)
                && state.navigation.active_room_id.is_none()
                && matches!(
                    state.navigation.event_navigation,
                    EventNavigationState::Idle
                )
        })
        .await;
    assert_eq!(
        final_state.room_list.active_filter,
        koushi_state::RoomListFilter::Unread,
        "a room-list filter selected while navigation was pending must survive cancel"
    );
    assert!(
        published_filters
            .iter()
            .all(|filter| *filter == koushi_state::RoomListFilter::Unread),
        "cancel/restore must not transiently overwrite the user's filter: {published_filters:?}"
    );
    assert_eq!(
        final_state.navigation.last_selection_by_space_id, prior_memory,
        "cancel must still restore prior Space selection memory"
    );
    assert_eq!(
        final_state.navigation.last_room_by_space_id, prior_legacy,
        "cancel must still restore prior legacy Space room memory"
    );
}

/// A room-list filter chosen while an event navigation is pending is preserved
/// across a superseding navigation and survives a subsequent cancel/restore.
#[tokio::test(start_paused = true)]
async fn room_list_filter_selected_while_navigation_is_pending_survives_supersession_and_cancel() {
    let mut in_space = unread_diagnostic_room(SPACE_ROOM);
    in_space.parent_space_ids = vec![SPACE.to_owned()];
    let mut dm_in_space = unread_diagnostic_room(ROOM);
    dm_in_space.is_dm = true;
    dm_in_space.dm_space_ids = vec![SPACE.to_owned()];
    let mut state = state_with(
        vec![in_space, dm_in_space, unread_diagnostic_room(OTHER_ROOM)],
        vec![koushi_state::SpaceSummary {
            space_id: SPACE.to_owned(),
            raw_name: None,
            display_name: "Synthetic space".to_owned(),
            avatar: None,
            join_rule: None,
            topic: None,
            child_room_ids: vec![SPACE_ROOM.to_owned()],
            parent_side_child_room_ids: vec![SPACE_ROOM.to_owned()],
            order: None,
        }],
        Some(SPACE_ROOM),
    );
    state.room_list.active_filter = koushi_state::RoomListFilter::Rooms;
    let prior_memory = state.navigation.last_selection_by_space_id.clone();
    let prior_legacy = state.navigation.last_room_by_space_id.clone();
    let mut harness = start_with(state);

    harness.navigate(request(1)).await;
    let _first = harness.manager.build_started().await;

    harness
        .select_room_list_filter(request(2), koushi_state::RoomListFilter::Unread)
        .await;
    harness
        .wait_for_state(
            "selecting a room-list filter while pending must apply it",
            |state| state.room_list.active_filter == koushi_state::RoomListFilter::Unread,
        )
        .await;

    // A second navigation supersedes the first and leaves SPACE for OTHER_ROOM in Home.
    harness
        .navigate_in(OTHER_ROOM, EventNavigationSource::Search, request(3))
        .await;
    let _second = harness.manager.build_started().await;

    while harness.event_rx.try_recv().is_ok() {}
    harness.close_focused_context(request(4)).await;
    let (_published, published_filters) = harness
        .wait_for_close_committed_with_filters(request(4))
        .await;

    let final_state = harness
        .wait_for_state(
            "cancel must restore the original Space and room while keeping the user's filter",
            |state| {
                state.navigation.active_space_id.as_deref() == Some(SPACE)
                    && state.navigation.active_room_id.as_deref() == Some(SPACE_ROOM)
                    && matches!(
                        state.navigation.event_navigation,
                        EventNavigationState::Idle
                    )
            },
        )
        .await;
    assert_eq!(
        final_state.room_list.active_filter,
        koushi_state::RoomListFilter::Unread,
        "a filter selected while pending must survive supersession and cancel"
    );
    assert!(
        published_filters
            .iter()
            .all(|filter| *filter == koushi_state::RoomListFilter::Unread),
        "cancel/restore must not transiently overwrite the user's filter: {published_filters:?}"
    );
    assert_eq!(
        final_state.navigation.last_selection_by_space_id,
        prior_memory
    );
    assert_eq!(final_state.navigation.last_room_by_space_id, prior_legacy);
}
