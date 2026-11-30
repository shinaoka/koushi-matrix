//! Local MCP bridge: a stdio launcher (`koushi-mcp`) talks to this crate over a
//! private local socket.
//!
//! The crate is a transport adapter over an `AccountRuntimeManager`. It
//! publishes `endpoint.json`, verifies the per-launch token, and dispatches tool
//! calls to the account runtimes it was handed. It never opens a crypto store
//! and never reads Matrix credentials, so the desktop app and the headless QA
//! harness host the same bridge. Tool calls are authorized by a
//! [`consent::ConsentBroker`], which asks the user in the app when a host has a
//! consent surface and fails closed when it does not.

mod allowed_rooms;
pub mod consent;
mod controller;
mod endpoint;
mod events;
mod grants;
mod handlers;
#[cfg(unix)]
mod owner_surface;
mod owner_view;
mod profile_limits;
#[cfg(unix)]
mod profile_socket;
/// Windows has no per-profile socket: the shared pipe serves every profile.
#[cfg(not(unix))]
mod profile_socket {
    use std::sync::Arc;

    use crate::profiles::ProfileSocket;
    use crate::server::Shared;
    use crate::subject::ProfileId;

    pub(crate) struct ProfileSockets;

    impl ProfileSockets {
        pub(crate) fn new(
            _shared: Shared,
            _shutdown: tokio::sync::watch::Receiver<bool>,
        ) -> Arc<Self> {
            Arc::new(Self)
        }
        pub(crate) async fn reconcile(self: &Arc<Self>) -> Vec<ProfileId> {
            Vec::new()
        }
        pub(crate) fn apply(
            self: &Arc<Self>,
            _rows: Vec<(ProfileId, ProfileSocket)>,
        ) -> Vec<ProfileId> {
            Vec::new()
        }
        pub(crate) fn close_all(&self) {}
        pub(crate) async fn join(&self, _grace: std::time::Duration) {}
    }
}
mod profile_state;
pub mod profile_view;
mod profiles;
mod recent_activity;
pub mod registration;
mod room_wake;
mod server;
mod spaces;
mod subject;
mod subscription;
mod wake_budget;

/// The tools the dispatcher serves. For the isolation tests, which are
/// generated from it so a new tool cannot ship without a row.
#[doc(hidden)]
pub fn tool_names() -> &'static [&'static str] {
    handlers::TOOLS
}

/// The IPC methods the dispatcher serves, for the same tests.
#[doc(hidden)]
pub fn method_names() -> &'static [&'static str] {
    server::METHODS
}

pub use allowed_rooms::{AllowedRooms, AllowedRoomsView, NarrowingView};
pub use controller::{CONTROLLER_METHODS, CreatedController};
pub use grants::{Need, StoreStatus};
#[cfg(unix)]
pub use owner_surface::{CreatedOwnerSurface, OwnerSurfaceConfig, OwnerSurfaceError};
pub use owner_view::{
    AuditRowView, AuditView, CandidateRoom, CandidateSlot, GrantChange, GrantFlags,
    OwnerSurfaceView, PoolSlotView, SurfaceState, TemplatePreview,
};
pub use profile_limits::TestLimits;
pub use profiles::{CreatedProfile, ProfileError, ProfileGrants, ProfileSocket};
pub use room_wake::{RoomWakeError, RoomWakeView};
pub use server::{BridgeHandle, start, start_with_limits};
pub use wake_budget::{BudgetWindow, HeldView, WakeBudget};

use std::path::PathBuf;

use koushi_core::CoreConnection;
use koushi_core::account_runtime_manager::AccountRuntimeManager;

/// One account the bridge may talk to. The desktop app builds these from its
/// runtime manager; the headless QA harness builds a single one.
pub struct BridgeAccount {
    pub id: String,
    pub homeserver: Option<String>,
    pub connection: CoreConnection,
    pub media_cache_dir: PathBuf,
}

/// The accounts a host exposes to MCP clients.
pub trait BridgeAccounts: Send + Sync + 'static {
    fn accounts(&self) -> Vec<BridgeAccount>;

    /// The account's durable mention feed (#2110), by the id `accounts` names
    /// it with. Hosts without one (the headless QA harness) have none.
    fn mention_feed(&self, _account_id: &str) -> Option<koushi_core::mention_feed::MentionFeed> {
        None
    }
}

impl BridgeAccounts for AccountRuntimeManager {
    /// Every tab bound to an account, named by its stable account id. A tab
    /// that signed in during this run still has its sign-in tab id, which
    /// would hide the account from assistants until the next launch and
    /// change the id its grants are keyed by.
    fn accounts(&self) -> Vec<BridgeAccount> {
        self.tab_descriptors()
            .into_iter()
            .filter_map(|tab| {
                let stable_id = tab.stable_account_id()?;
                let connection = self.tab_connection(&tab.id)?;
                let media_cache_dir = self.media_cache_dir_for_tab(&tab.id)?;
                Some(BridgeAccount {
                    id: stable_id.as_str().to_owned(),
                    homeserver: tab.homeserver.clone(),
                    connection,
                    media_cache_dir,
                })
            })
            .collect()
    }

    fn mention_feed(&self, account_id: &str) -> Option<koushi_core::mention_feed::MentionFeed> {
        // The stable account id is `account:<matrix user id>`.
        self.mention_feed_registry()
            .feed_for_user(account_id.strip_prefix("account:")?)
    }
}

#[cfg(test)]
mod dispatch_surface_tests;
