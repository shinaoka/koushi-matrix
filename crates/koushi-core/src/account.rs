//! AccountActor ownership façade.

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum RoomEventLookupResult {
    /// #1854: the lookup also reports the thread the event replies into, so a
    /// threaded navigation target can be routed to the thread pane.
    Located {
        thread_root_event_id: Option<String>,
    },
    Missing,
    Failed,
    /// The room event cache does not hold the target and no remote lookup ran.
    /// The focused build's `/context` is the first remote lookup (#2039).
    NotCached,
}

mod account_management;
mod account_notifications;
#[cfg(test)]
mod account_notifications_tests;
mod actor;
mod avatar_demand;
mod contact_security;
#[cfg(test)]
mod contact_security_tests;
mod direct_action_ledger;
mod history_export;
mod image_packs;
pub(crate) use image_packs::download_image_pack_thumbnail;
#[cfg(test)]
mod image_packs_tests;
mod kept_recovery_key;
mod local_data_cleanup;
mod own_sessions;
mod profile;
pub(crate) use profile::download_avatar_thumbnail;
#[cfg(test)]
mod profile_tests;
mod recovery_backup;
mod recovery_key_question;
mod routing;
mod runtime_children;
mod saved_messages;
#[cfg(test)]
mod saved_messages_tests;
mod scheduled_send;
mod session_check;
mod session_lifecycle;
mod sliding_sync;
#[cfg(test)]
pub(crate) mod test_support;
mod trust_gate;
mod verification;

pub(crate) use actor::AccountMessage;
pub use actor::{AccountActor, AccountActorHandle};
pub use trust_gate::VerificationMethodDiscoveryResult;
#[cfg(test)]
pub use verification::SyntheticVerificationTerminal;
