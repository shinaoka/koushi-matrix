use serde::{Deserialize, Serialize};

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub enum SyncState {
    Stopped,
    Starting,
    Running,
    Failed { reason: String },
    Reconnecting { reason: String },
}

// #1985: `reason` is whatever the transport reported, so it can carry
// identities or server text; a diagnostic dump reports the state, not the text.
impl std::fmt::Debug for SyncState {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stopped => formatter.write_str("Stopped"),
            Self::Starting => formatter.write_str("Starting"),
            Self::Running => formatter.write_str("Running"),
            Self::Failed { .. } => formatter
                .debug_struct("Failed")
                .field("reason", &"Reason(..)")
                .finish(),
            Self::Reconnecting { .. } => formatter
                .debug_struct("Reconnecting")
                .field("reason", &"Reason(..)")
                .finish(),
        }
    }
}

/// #2894: reason of a `Reconnecting` whose restarts keep failing without
/// progress while the server answers. Attempts go on, ever less often, so the
/// user is offered an immediate one.
pub const SYNC_REASON_STALLED: &str = "sync_stalled";

/// Reason of a `Failed` that needs a new sign-in; restarting cannot help.
const SYNC_REASON_AUTH: &str = "sync_failed_auth";

impl SyncState {
    /// Whether to offer the user "retry now", which is
    /// `SyncCommand::Restart`. Ordinary reconnecting heals by itself and an
    /// authentication failure needs a sign-in, so neither offers it.
    pub fn offers_retry(&self) -> bool {
        match self {
            Self::Reconnecting { reason } => reason == SYNC_REASON_STALLED,
            Self::Failed { reason } => reason != SYNC_REASON_AUTH,
            Self::Stopped | Self::Starting | Self::Running => false,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SyncLifecycleStatus {
    Stopped,
    Starting,
    Running,
    Failed { reason: String },
    Reconnecting { reason: String },
}
