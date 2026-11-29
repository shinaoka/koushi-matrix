//! #2133: the owner's per-room wake policy for an agent profile. Core decides
//! at intake (see `koushi-core` `mention_feed`); the host validates the owner's
//! write against the profile and its account's rooms, and projects each
//! profile's rooms with their current policy for the settings page.
#![cfg(unix)]

#[path = "../support/mod.rs"]
#[expect(
    clippy::duplicate_mod,
    reason = "suite aggregation preserves feature-local fixture scopes and registered helper tests"
)]
mod support;

use std::sync::Arc;

use koushi_core::runtime::CoreRuntime;
use koushi_mcp_host::consent::{ConsentBroker, ConsentMode, ProfileId};
use koushi_mcp_host::{BridgeAccount, BridgeAccounts, ProfileGrants, RoomWakeError};
use koushi_state::RoomWakePolicy;

const USER: &str = "@member1:example.invalid";
const ACCOUNT: &str = "account:@member1:example.invalid";
const WORK: &str = "!work:example.invalid";
const CHAT: &str = "!chat:example.invalid";
const NOT_JOINED: &str = "!elsewhere:example.invalid";

struct One {
    core: Arc<CoreRuntime>,
    media: std::path::PathBuf,
}

impl BridgeAccounts for One {
    fn accounts(&self) -> Vec<BridgeAccount> {
        vec![BridgeAccount {
            id: ACCOUNT.to_owned(),
            homeserver: None,
            connection: self.core.attach(),
            media_cache_dir: self.media.clone(),
        }]
    }
}

struct World {
    _dir: tempfile::TempDir,
    accounts: Arc<One>,
    broker: Arc<ConsentBroker>,
    profile: ProfileId,
}

impl World {
    async fn start() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let core = Arc::new(CoreRuntime::start_with_data_dir(dir.path().join("core")));
        support::sign_in(&core).await;
        support::mark_agent_account(&core, USER).await;
        let mut chat = support::room(CHAT);
        chat.is_dm = true;
        chat.display_label = "Member 2".to_owned();
        support::apply_actions(
            &core,
            vec![koushi_state::AppAction::RoomListUpdated {
                spaces: Vec::new(),
                rooms: vec![support::room(WORK), chat],
            }],
        )
        .await;
        support::wait_for_room(&core, CHAT).await;
        let media = dir.path().join("media");
        let accounts = Arc::new(One { core, media });
        let broker = ConsentBroker::new(dir.path().join("app"), ConsentMode::FailClosed);
        let created = broker
            .create_profile(&*accounts, "Worker", ACCOUNT, ProfileGrants::default())
            .await
            .expect("profile");
        Self {
            _dir: dir,
            accounts,
            broker,
            profile: created.profile_id,
        }
    }

    /// The profile's rows as the settings page receives them.
    async fn rooms(&self) -> Vec<(String, bool, RoomWakePolicy)> {
        self.broker.refresh_profiles(&*self.accounts).await;
        let state = self.broker.refresh();
        let profile = state
            .profiles
            .iter()
            .find(|profile| profile.profile_id == self.profile.as_str())
            .expect("profile row");
        profile
            .room_wake
            .iter()
            .map(|room| (room.room_id.clone(), room.is_dm, room.policy))
            .collect()
    }

    async fn set(&self, room: &str, policy: RoomWakePolicy) -> Result<(), RoomWakeError> {
        self.broker
            .set_room_wake(&*self.accounts, &self.profile, room, policy)
            .await
    }
}

#[tokio::test]
async fn the_projection_lists_the_profiles_rooms_with_the_default_policy() {
    let world = World::start().await;
    let rooms = world.rooms().await;
    assert_eq!(
        rooms,
        vec![
            (CHAT.to_owned(), true, RoomWakePolicy::Mentions),
            (WORK.to_owned(), false, RoomWakePolicy::Mentions),
        ]
    );
}

#[tokio::test]
async fn the_owners_write_round_trips_through_core_into_the_projection() {
    let world = World::start().await;
    world.set(WORK, RoomWakePolicy::None).await.expect("set");
    let policy = |rooms: &[(String, bool, RoomWakePolicy)], id: &str| {
        rooms.iter().find(|row| row.0 == id).map(|row| row.2)
    };
    let rooms = world.rooms().await;
    assert_eq!(policy(&rooms, WORK), Some(RoomWakePolicy::None));
    assert_eq!(policy(&rooms, CHAT), Some(RoomWakePolicy::Mentions));
    // The fact Core's intake reads is the same one.
    let snapshot = world.accounts.core.attach().snapshot();
    assert_eq!(
        snapshot
            .settings
            .values
            .agent_accounts
            .wake_policy_for(USER, WORK),
        RoomWakePolicy::None
    );

    world.set(WORK, RoomWakePolicy::All).await.expect("set");
    assert_eq!(
        policy(&world.rooms().await, WORK),
        Some(RoomWakePolicy::All)
    );
    world
        .set(WORK, RoomWakePolicy::Mentions)
        .await
        .expect("set");
    assert_eq!(
        policy(&world.rooms().await, WORK),
        Some(RoomWakePolicy::Mentions)
    );
}

#[tokio::test]
async fn a_room_the_profile_is_not_in_is_a_typed_refusal_and_changes_nothing() {
    let world = World::start().await;
    assert_eq!(
        world.set(NOT_JOINED, RoomWakePolicy::None).await,
        Err(RoomWakeError::RoomNotJoined)
    );
    assert_eq!(
        world.set("not a room id", RoomWakePolicy::None).await,
        Err(RoomWakeError::RoomNotJoined)
    );
    let snapshot = world.accounts.core.attach().snapshot();
    assert!(snapshot.settings.values.agent_accounts.room_wake.is_empty());
}

#[tokio::test]
async fn an_unknown_profile_is_a_typed_refusal() {
    let world = World::start().await;
    let stranger = ProfileId::parse("prof_00000000000000000000000000000000").expect("id");
    assert_eq!(
        world
            .broker
            .set_room_wake(&*world.accounts, &stranger, WORK, RoomWakePolicy::None)
            .await,
        Err(RoomWakeError::ProfileNotFound)
    );
}
