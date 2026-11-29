//! The owner's per-account sender list at intake (D8).
//!
//! An account with a list uses it instead of the device-wide set; an account
//! without one behaves as before. The owner's global `removed` always wins and an
//! account never wakes itself. A non-listed sender produces no row at all.

use super::*;
use koushi_state::{
    AgentAccountPatch, AgentAccountRole, AgentRoomWakePatch, AgentWakeSendersPatch,
    MentionAllowedSenders, RoomWakePolicy, SettingsPatch, SettingsPatchScope,
};
use std::sync::Arc;

const A: &str = "@agent-a:x";
const B: &str = "@agent-b:x";
const OWNER: &str = "@owner:x";
const COORD: &str = "@coord:x";
const STRANGER: &str = "@stranger:x";
const ROOM: &str = "!r:example.invalid";

fn candidate(event: &str, sender: &str) -> MentionCandidate {
    MentionCandidate {
        room_id: ROOM.to_owned(),
        event_id: Some(event.to_owned()),
        sender: sender.to_owned(),
        timestamp_ms: now_ms(),
        thread_root: None,
        kind: MentionKind::Mention,
        message_kind: None,
        mime_type: None,
        size_bytes: None,
        sender_device_id: None,
        sender_trust: None,
    }
}

struct World {
    registry: Arc<MentionFeedRegistry>,
    a: MentionIntake,
    b: MentionIntake,
    settings: crate::settings::SettingsStore,
}

fn world(dir: &tempfile::TempDir) -> World {
    let settings = crate::settings::SettingsStore::new(dir.path());
    let registry = Arc::new(MentionFeedRegistry::new(settings.clone()));
    let mut intakes = Vec::new();
    for id in [A, B] {
        let feed = MentionFeed::open(None, 0, |_| true).expect("open");
        registry.account_started(id, feed.clone());
        intakes.push(MentionIntake::new(
            feed,
            registry.clone(),
            id.parse().expect("user id"),
        ));
    }
    registry.account_started(OWNER, MentionFeed::open(None, 0, |_| true).expect("open"));
    registry.set_persisted_accounts([A, B, OWNER]);
    for id in [A, B] {
        save(
            &settings,
            SettingsPatch {
                agent_account: Some(AgentAccountPatch {
                    user_id: id.to_owned(),
                    role: Some(AgentAccountRole::default()),
                }),
                ..Default::default()
            },
        );
    }
    let b = intakes.pop().expect("b");
    let a = intakes.pop().expect("a");
    World {
        registry,
        a,
        b,
        settings,
    }
}

fn save(settings: &crate::settings::SettingsStore, mut patch: SettingsPatch) {
    patch.scope = Some(SettingsPatchScope::App);
    settings.save_patch(&patch).expect("save");
}

fn list(world: &World, account: &str, senders: Option<&[&str]>) {
    save(
        &world.settings,
        SettingsPatch {
            agent_wake_senders: Some(AgentWakeSendersPatch {
                user_id: account.to_owned(),
                senders: senders.map(|list| list.iter().map(|id| (*id).to_owned()).collect()),
            }),
            ..Default::default()
        },
    );
}

fn global(world: &World, added: &[&str], removed: &[&str]) {
    save(
        &world.settings,
        SettingsPatch {
            mcp_allowed_senders: Some(MentionAllowedSenders {
                added: added.iter().map(|id| (*id).to_owned()).collect(),
                removed: removed.iter().map(|id| (*id).to_owned()).collect(),
            }),
            ..Default::default()
        },
    );
}

async fn count(world: &World, account: &str) -> usize {
    world
        .registry
        .feed_for_user(account)
        .expect("feed")
        .wait(None, Duration::ZERO, 100)
        .await
        .expect("page")
        .entries
        .len()
}

#[tokio::test]
async fn a_sender_listed_for_one_account_wakes_that_account_and_not_the_other() {
    let dir = tempfile::tempdir().expect("tempdir");
    let w = world(&dir);
    list(&w, A, Some(&[COORD]));
    list(&w, B, Some(&[STRANGER]));
    w.a.offer(candidate("$1", COORD)).await;
    w.b.offer(candidate("$2", COORD)).await;
    assert_eq!((count(&w, A).await, count(&w, B).await), (1, 0));
    w.a.offer(candidate("$3", STRANGER)).await;
    w.b.offer(candidate("$4", STRANGER)).await;
    assert_eq!((count(&w, A).await, count(&w, B).await), (1, 1));
}

#[tokio::test]
async fn an_account_with_a_list_does_not_use_the_derived_default_or_global_added() {
    let dir = tempfile::tempdir().expect("tempdir");
    let w = world(&dir);
    global(&w, &[STRANGER], &[]);
    list(&w, A, Some(&[COORD]));
    // The owner is in the derived default and the stranger is globally added:
    // neither applies to an account with its own list.
    w.a.offer(candidate("$o", OWNER)).await;
    w.a.offer(candidate("$s", STRANGER)).await;
    assert_eq!(count(&w, A).await, 0);
    // The account without a list still takes both.
    w.b.offer(candidate("$o2", OWNER)).await;
    w.b.offer(candidate("$s2", STRANGER)).await;
    assert_eq!(count(&w, B).await, 2);
}

#[tokio::test]
async fn an_empty_list_is_nobody_and_clearing_it_restores_the_default() {
    let dir = tempfile::tempdir().expect("tempdir");
    let w = world(&dir);
    list(&w, A, Some(&[]));
    w.a.offer(candidate("$1", OWNER)).await;
    assert_eq!(count(&w, A).await, 0);
    list(&w, A, None);
    w.a.offer(candidate("$2", OWNER)).await;
    assert_eq!(count(&w, A).await, 1);
}

/// The additive pin: with no per-account list the pre-D8 expectations hold, in
/// the same order as `only_allowed_senders_enter_the_feed`.
#[tokio::test]
async fn an_account_without_a_list_behaves_exactly_as_before() {
    let dir = tempfile::tempdir().expect("tempdir");
    let w = world(&dir);
    w.a.offer(candidate("$owner", OWNER)).await;
    w.a.offer(candidate("$stranger", STRANGER)).await;
    assert_eq!(count(&w, A).await, 1);
    global(&w, &[STRANGER], &[]);
    w.a.offer(candidate("$stranger2", STRANGER)).await;
    assert_eq!(count(&w, A).await, 2);
    global(&w, &[], &[OWNER]);
    w.a.offer(candidate("$owner2", OWNER)).await;
    assert_eq!(count(&w, A).await, 2);
    // Another agent is not in the derived default.
    w.a.offer(candidate("$b", B)).await;
    assert_eq!(count(&w, A).await, 2);
    // A list on B does not touch A.
    list(&w, B, Some(&[COORD]));
    global(&w, &[], &[]);
    w.a.offer(candidate("$owner3", OWNER)).await;
    assert_eq!(count(&w, A).await, 3);
}

#[tokio::test]
async fn the_global_removed_wins_over_a_per_account_listing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let w = world(&dir);
    list(&w, A, Some(&[COORD, STRANGER]));
    global(&w, &[], &[COORD]);
    w.a.offer(candidate("$c", COORD)).await;
    assert_eq!(count(&w, A).await, 0);
    w.a.offer(candidate("$s", STRANGER)).await;
    assert_eq!(count(&w, A).await, 1);
    // `added` and `removed` cannot both hold inside the global list, so the
    // per-account entry is blocked only while the id is in `removed`.
    global(&w, &[], &[]);
    w.a.offer(candidate("$c2", COORD)).await;
    assert_eq!(count(&w, A).await, 2);
}

#[tokio::test]
async fn an_account_listing_itself_still_wakes_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let w = world(&dir);
    list(&w, A, Some(&[A]));
    w.a.offer(candidate("$self", A)).await;
    assert_eq!(count(&w, A).await, 0);
    assert!(!w.registry.sender_allowed(A, A));
}

#[tokio::test]
async fn the_room_wake_policy_still_gates_on_top_of_the_list() {
    let dir = tempfile::tempdir().expect("tempdir");
    let w = world(&dir);
    list(&w, A, Some(&[COORD]));
    save(
        &w.settings,
        SettingsPatch {
            agent_room_wake: Some(AgentRoomWakePatch {
                user_id: A.to_owned(),
                room_id: ROOM.to_owned(),
                policy: RoomWakePolicy::None,
            }),
            ..Default::default()
        },
    );
    w.a.offer(candidate("$c", COORD)).await;
    assert_eq!(count(&w, A).await, 0);
}
