//! #2780: the AppActor side of the local message-indexing policy.
//!
//! The AccountActor mailbox starts full and only the test drains it, so a
//! settings command that awaited it, or its fence, would never let the loop take
//! the next action batch. That is the deadlock these tests exclude: an actor
//! waiting for room in the action queue while the AppActor waits for the actor.

use std::collections::BTreeSet;

use super::navigation_network::{
    BlockedMailbox, LIVENESS_DEADLINE, ROOM_A, ROOM_B, SPACE, SPACE_ROOM, navigation_state, request,
};
use super::*;
use koushi_state::LocalIndexingOverride::{Allow, Disable};
use koushi_state::{LocalIndexingOverride, RoomPreference, RoomPreferencesState};

/// One fence as the AccountActor receives it.
struct Fence {
    disabled: BTreeSet<String>,
    response: oneshot::Sender<()>,
}

/// One crawler notification as the AccountActor receives it.
struct Notified {
    disabled: BTreeSet<String>,
    resolved: bool,
}

struct Case {
    mailbox: BlockedMailbox,
    store: StoreActor,
    credentials: tempfile::TempDir,
    key_id: koushi_protocol::SessionKeyId,
}

fn rooms(ids: &[&str]) -> BTreeSet<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn preferences(entries: &[(&str, LocalIndexingOverride)]) -> RoomPreferencesState {
    RoomPreferencesState {
        rooms: entries
            .iter()
            .map(|(room_id, preference)| {
                (
                    (*room_id).to_owned(),
                    RoomPreference {
                        local_indexing: Some(*preference),
                        ..RoomPreference::default()
                    },
                )
            })
            .collect(),
    }
}

fn room_list(state: &AppState) -> AppAction {
    AppAction::RoomListUpdated {
        spaces: state.spaces.clone(),
        rooms: state.rooms.iter().cloned().collect(),
    }
}

impl Case {
    /// `loaded`: whether the fixture's state already holds the preferences.
    async fn start(loaded: bool) -> Self {
        let state = navigation_state();
        let SessionState::Ready(info) = &state.session else {
            unreachable!("the fixture is ready");
        };
        let key_id = session_key_id_from_info(info);
        let credentials = tempfile::tempdir().expect("credentials directory");
        let mut store = None;
        let mailbox = BlockedMailbox::start_with(state, |actor| {
            // The fixture's own data directory, with file credentials.
            let file_store = crate::store::StoreActor::with_backend(
                koushi_store::CredentialStoreBackend::FileDir(
                    koushi_store::FileCredentialStore::new(credentials.path()),
                ),
                credentials.path().join("data"),
            );
            store = Some(file_store.clone());
            actor.composer_draft_store_actor = file_store;
            if !loaded {
                actor.indexing_policy = Default::default();
            }
        })
        .await;
        Self {
            mailbox,
            store: store.expect("installed store"),
            credentials,
            key_id,
        }
    }

    async fn set(&self, sequence: u64, room_id: &str, preference: Option<LocalIndexingOverride>) {
        let _admitted = self
            .mailbox
            .submit(CoreCommand::App(AppCommand::SetRoomIndexingOverride {
                request_id: request(sequence),
                room_id: room_id.to_owned(),
                preference,
            }))
            .await;
    }

    async fn act(&self, action: AppAction) {
        executor::timeout(LIVENESS_DEADLINE, self.mailbox.action_tx.send(vec![action]))
            .await
            .expect("the loop takes actions")
            .expect("action ingress remains open");
    }

    /// Take AccountActor messages until `pick` accepts one.
    async fn take<T>(
        &mut self,
        what: &str,
        mut pick: impl FnMut(AccountMessage) -> Option<T>,
    ) -> T {
        executor::timeout(LIVENESS_DEADLINE, async {
            loop {
                let message = self
                    .mailbox
                    .account_rx
                    .recv()
                    .await
                    .expect("account mailbox remains open");
                if let Some(found) = pick(message) {
                    return found;
                }
            }
        })
        .await
        .unwrap_or_else(|_| panic!("timed out: {what}"))
    }

    async fn fence(&mut self) -> Fence {
        self.take("a policy fence", |message| match message {
            AccountMessage::SyncSearchIndexingPolicy {
                disabled_room_ids,
                response,
            } => Some(Fence {
                disabled: disabled_room_ids,
                response,
            }),
            _ => None,
        })
        .await
    }

    async fn notified(&mut self) -> Notified {
        self.take("a crawler notification", |message| match message {
            AccountMessage::NotifySearchCrawlerRoomsAvailable {
                disabled_room_ids,
                policy_resolved,
                ..
            } => Some(Notified {
                disabled: disabled_room_ids,
                resolved: policy_resolved,
            }),
            _ => None,
        })
        .await
    }

    fn published(&self) -> BTreeSet<String> {
        koushi_state::disabled_indexing_rooms(&self.mailbox.published())
    }

    async fn wait_published(&mut self, expected: &[&str]) {
        let expected = rooms(expected);
        self.mailbox
            .wait_for_snapshot(|state| koushi_state::disabled_indexing_rooms(state) == expected)
            .await;
    }

    async fn failure(&mut self, sequence: u64) -> CoreFailure {
        executor::timeout(LIVENESS_DEADLINE, async {
            loop {
                let event = self.mailbox.event_rx.recv().await.expect("event stream");
                if let CoreEvent::OperationFailed {
                    request_id,
                    failure,
                } = &event
                    && *request_id == request(sequence)
                {
                    return failure.clone();
                }
            }
        })
        .await
        .expect("the command settles")
    }

    fn saved(&self) -> RoomPreferencesState {
        self.store
            .load_room_preferences(&self.key_id)
            .expect("readable preferences")
    }

    fn preferences_file(&self) -> std::path::PathBuf {
        fn find(directory: &std::path::Path) -> Option<std::path::PathBuf> {
            std::fs::read_dir(directory)
                .ok()?
                .flatten()
                .find_map(|entry| {
                    let path = entry.path();
                    if path.is_dir() {
                        find(&path)
                    } else {
                        (path.file_name()? == "preferences.v1.enc").then_some(path)
                    }
                })
        }
        find(self.credentials.path()).expect("a saved preferences file")
    }
}

/// The reported deadlock: neither a full AccountActor mailbox nor an unanswered
/// fence may stop the loop from taking actions and commands.
#[tokio::test]
async fn a_settings_command_never_stops_the_action_loop() {
    let mut case = Case::start(true).await;
    case.set(1, ROOM_A, Some(Disable)).await;
    // The mailbox is full: the fence cannot even be sent.
    case.mailbox.drain_action_batches().await;
    case.mailbox.select_room(request(2), ROOM_B).await;
    case.mailbox
        .wait_for_snapshot(|state| state.navigation.active_room_id.as_deref() == Some(ROOM_B))
        .await;
    assert!(
        case.published().is_empty(),
        "nothing is claimed before the fence settles"
    );

    let fence = case.fence().await;
    assert_eq!(fence.disabled, rooms(&[ROOM_A]));
    // The AccountActor owns the fence and still emits actions.
    case.mailbox.drain_action_batches().await;
    assert!(case.published().is_empty());
    assert_eq!(case.saved(), RoomPreferencesState::default());

    fence.response.send(()).expect("the loop awaits the answer");
    case.wait_published(&[ROOM_A]).await;
    case.mailbox.drain_action_batches().await;
    assert_eq!(case.saved(), preferences(&[(ROOM_A, Disable)]));
}

/// Commands that pile up behind one fence are committed one by one, in order,
/// and every fence covers all of them.
#[tokio::test]
async fn repeated_choices_converge_in_order() {
    let mut case = Case::start(true).await;
    case.set(1, ROOM_A, Some(Disable)).await;
    case.set(2, ROOM_A, None).await;
    case.set(3, SPACE, Some(Disable)).await;
    case.set(4, ROOM_A, Some(Allow)).await;
    case.mailbox.drain_action_batches().await;

    let first = case.fence().await;
    assert!(first.disabled.is_superset(&rooms(&[ROOM_A])));
    first.response.send(()).unwrap();
    for _ in 0..3 {
        let fence = case.fence().await;
        assert!(
            fence.disabled.contains(SPACE_ROOM),
            "a waiting exclusion is enforced from the start"
        );
        fence.response.send(()).unwrap();
    }
    case.wait_published(&[SPACE_ROOM]).await;
    case.mailbox.drain_action_batches().await;
    case.mailbox.drain_action_batches().await;
    assert_eq!(
        case.saved(),
        preferences(&[(SPACE, Disable), (ROOM_A, Allow)])
    );
}

/// A room is enabled for the writers only after the state says so.
#[tokio::test]
async fn enabling_a_room_is_published_before_it_is_enforced() {
    let mut case = Case::start(true).await;
    case.set(1, ROOM_A, Some(Disable)).await;
    case.fence().await.response.send(()).unwrap();
    case.wait_published(&[ROOM_A]).await;

    case.set(2, ROOM_A, None).await;
    let fence = case.fence().await;
    assert_eq!(
        fence.disabled,
        rooms(&[ROOM_A]),
        "still excluded while the change waits"
    );
    fence.response.send(()).unwrap();
    case.wait_published(&[]).await;
    let notified = case.notified().await;
    assert!(notified.resolved);
    assert!(notified.disabled.is_empty());
}

/// The actor that owned the fence is gone: the command fails, the state keeps
/// the old choice, and the next command works.
#[tokio::test]
async fn a_lost_fence_fails_its_command_and_not_the_next_one() {
    let mut case = Case::start(true).await;
    case.set(1, ROOM_A, Some(Disable)).await;
    drop(case.fence().await);
    assert_eq!(case.failure(1).await, CoreFailure::SessionRequired);
    assert!(case.published().is_empty());
    case.set(2, ROOM_B, Some(Disable)).await;
    case.fence().await.response.send(()).unwrap();
    case.wait_published(&[ROOM_B]).await;
}

/// A choice admitted before the shutdown is saved, fence or not.
#[tokio::test]
async fn shutdown_saves_a_choice_whose_fence_is_unanswered() {
    let mut case = Case::start(true).await;
    case.set(1, ROOM_A, Some(Disable)).await;
    let fence = case.fence().await;
    let (closed, _) = mpsc::channel(1);
    case.mailbox.command_tx = closed;
    let acknowledged = case
        .take("the ordered shutdown", |message| match message {
            AccountMessage::ShutdownWithAck { acknowledged } => Some(acknowledged),
            _ => None,
        })
        .await;
    assert_eq!(case.saved(), preferences(&[(ROOM_A, Disable)]));
    acknowledged.send(true).unwrap();
    drop(fence);
}

/// Preferences that cannot be read are not an empty policy. The rooms stay held,
/// the unread choices are never overwritten, and a later load releases them.
#[tokio::test]
async fn unreadable_preferences_hold_indexing_until_they_load() {
    let mut case = Case::start(false).await;
    let stored = preferences(&[(ROOM_B, Disable)]);
    case.store
        .save_room_preferences(&case.key_id, &stored)
        .unwrap();
    let file = case.preferences_file();
    let readable = std::fs::read(&file).unwrap();
    std::fs::write(&file, b"damaged").unwrap();
    let damaged = std::fs::read(&file).unwrap();

    let state = navigation_state();
    case.act(room_list(&state)).await;
    let held = case.notified().await;
    assert!(!held.resolved, "a failed load leaves the policy unknown");

    case.set(1, ROOM_A, Some(Disable)).await;
    assert_eq!(case.failure(1).await, CoreFailure::StoreUnavailable);
    case.act(AppAction::RoomUrlPreviewOverrideSet {
        request_id: 7,
        room_id: ROOM_A.to_owned(),
        enabled: false,
    })
    .await;
    case.mailbox.drain_action_batches().await;
    assert_eq!(
        std::fs::read(&file).unwrap(),
        damaged,
        "no other setting may replace the choices that could not be read"
    );
    assert!(case.published().is_empty());

    std::fs::write(&file, readable).unwrap();
    case.act(room_list(&state)).await;
    loop {
        let notified = case.notified().await;
        if notified.resolved {
            assert_eq!(notified.disabled, rooms(&[ROOM_B]));
            break;
        }
    }
    case.wait_published(&[ROOM_B]).await;
}
