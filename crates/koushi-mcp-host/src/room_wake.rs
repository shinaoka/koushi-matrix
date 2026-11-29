//! The owner's per-room wake policy for an agent profile (#2133, host side).
//!
//! Core decides: the feed intake reads [`koushi_state::RoomWakePolicy`] from the
//! device settings and records no row a room's policy refuses (see
//! `koushi-core` `mention_feed`). This module only
//!
//! - projects each profile's rooms with their current policy, from the bound
//!   account's snapshot, so the settings page renders Rust's values; and
//! - validates the owner's write (the profile exists, its account is an agent
//!   account, the room is one the account has joined) before it is submitted to
//!   Core as a settings patch.
//!
//! The write is an owner path like the allowed rooms: no IPC method reaches it
//! (a test scans `handlers.rs` and `server.rs` for it).

use koushi_state::{AgentRoomWakePatch, AppState, RoomWakePolicy, SettingsPatch};
use serde::Serialize;

/// Why the owner's write was refused. Closed set, no prose.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RoomWakeError {
    /// No profile has that id.
    ProfileNotFound,
    /// The profile's account is not signed in on this host.
    AccountUnavailable,
    /// The profile's account lost its agent role.
    NotAgentAccount,
    /// The account has not joined that room.
    RoomNotJoined,
    /// The store could not be read, or Core did not take the command.
    Io,
}

/// One room of a profile's account with the policy in force, as the settings
/// page shows it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RoomWakeView {
    pub room_id: String,
    pub name: String,
    pub is_dm: bool,
    pub policy: RoomWakePolicy,
}

/// The rooms `user_id`'s account has joined, with the owner's policy for each:
/// direct chats first, then by name, so the list is stable between refreshes.
pub(crate) fn project(state: &AppState, user_id: &str) -> Vec<RoomWakeView> {
    let agent_accounts = &state.settings.values.agent_accounts;
    let mut rooms: Vec<RoomWakeView> = state
        .rooms
        .iter()
        .map(|room| RoomWakeView {
            room_id: room.room_id.clone(),
            name: room.display_label.clone(),
            is_dm: room.is_dm,
            policy: agent_accounts.wake_policy_for(user_id, &room.room_id),
        })
        .collect();
    rooms.sort_by(|a, b| {
        b.is_dm
            .cmp(&a.is_dm)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.room_id.cmp(&b.room_id))
    });
    rooms
}

/// The patch Core applies, after the write was validated against `state`.
pub(crate) fn validated_patch(
    state: &AppState,
    user_id: &str,
    room_id: &str,
    policy: RoomWakePolicy,
) -> Result<SettingsPatch, RoomWakeError> {
    if !state.is_agent_account() {
        return Err(RoomWakeError::NotAgentAccount);
    }
    if !state.rooms.iter().any(|room| room.room_id == room_id) {
        return Err(RoomWakeError::RoomNotJoined);
    }
    Ok(SettingsPatch {
        scope: Some(koushi_state::SettingsPatchScope::App),
        agent_room_wake: Some(AgentRoomWakePatch {
            user_id: user_id.to_owned(),
            room_id: room_id.to_owned(),
            policy,
        }),
        ..SettingsPatch::default()
    })
}
