//! The owner surface's data, as the settings page renders it.
//!
//! These types exist on every platform: they are data for the UI. Only the
//! socket, the credential file and the peer check (`owner_surface`) need
//! Unix-domain sockets, so a build without them still compiles the desktop
//! command layer and answers with [`OwnerSurfaceView::unsupported`], which the
//! page draws as "not supported on this platform".

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::ProfileGrants;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct GrantFlags {
    pub read: bool,
    pub send: bool,
    pub attachments: bool,
    pub message_actions: bool,
    pub draft: bool,
}

impl From<ProfileGrants> for GrantFlags {
    fn from(g: ProfileGrants) -> Self {
        Self {
            read: g.read,
            send: g.send,
            attachments: g.attachments,
            message_actions: g.message_actions,
            draft: g.draft,
        }
    }
}

impl From<GrantFlags> for ProfileGrants {
    fn from(g: GrantFlags) -> Self {
        Self {
            read: g.read,
            send: g.send,
            attachments: g.attachments,
            message_actions: g.message_actions,
            draft: g.draft,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceState {
    /// No `scope.json`: never enabled.
    Off,
    /// Switched on (the listener is bound when the bridge runs).
    On,
    /// Switched off by the owner; credential, scope and audit are kept.
    Disabled,
    /// `scope.json` exists and cannot be used; it is left as it is.
    Unusable,
    /// This platform has no owner surface (it needs Unix-domain sockets).
    Unsupported,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct PoolSlotView {
    pub account_id: String,
    pub available: bool,
    pub agent_account: bool,
    pub scope_rooms: Vec<String>,
    pub held: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CandidateRoom {
    pub room_id: String,
    pub name: String,
}

/// An agent account the owner may put in the pool, with the rooms it has
/// joined (the owner picks the scope rooms from these).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CandidateSlot {
    pub account_id: String,
    pub rooms: Vec<CandidateRoom>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AuditRowView {
    pub time_ms: u64,
    pub method: String,
    pub outcome: String,
    pub reason: String,
    /// `owner` (the app's own path), `dispatcher` (an authenticated request) or
    /// `unauthenticated` (refused before authentication).
    pub caller: &'static str,
    pub credential_id: Option<String>,
    pub peer_uid: Option<u32>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct AuditView {
    /// Where the append-only files live.
    pub dir: Option<String>,
    pub rows: Vec<AuditRowView>,
    /// The files exist and could not be read.
    pub unreadable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct OwnerSurfaceView {
    pub state: SurfaceState,
    pub enabled: bool,
    /// The socket is bound right now.
    pub listening: bool,
    pub credential_id: Option<String>,
    pub secret_path: Option<String>,
    pub socket_path: Option<String>,
    pub pool: Vec<PoolSlotView>,
    pub templates: BTreeMap<String, GrantFlags>,
    pub sender_ceiling: BTreeMap<String, Vec<String>>,
    pub socket_group: Option<u32>,
    pub socket_root: Option<String>,
    pub held_slots: Vec<String>,
    /// How many dispatcher-created profiles exist.
    pub dispatcher_profiles: usize,
    pub audit: AuditView,
    /// What the enable form offers: agent accounts and their joined rooms.
    pub candidate_slots: Vec<CandidateSlot>,
    /// What the enable form offers as senders: signed-in, non-agent accounts.
    pub candidate_senders: Vec<String>,
}

impl OwnerSurfaceView {
    /// The view where there is no owner surface (not Unix).
    pub fn unsupported() -> Self {
        Self::empty(SurfaceState::Unsupported)
    }

    pub(crate) fn empty(state: SurfaceState) -> Self {
        Self {
            state,
            enabled: false,
            listening: false,
            credential_id: None,
            secret_path: None,
            socket_path: None,
            pool: Vec::new(),
            templates: BTreeMap::new(),
            sender_ceiling: BTreeMap::new(),
            socket_group: None,
            socket_root: None,
            held_slots: Vec::new(),
            dispatcher_profiles: 0,
            audit: AuditView {
                dir: None,
                rows: Vec::new(),
                unreadable: false,
            },
            candidate_slots: Vec::new(),
            candidate_senders: Vec::new(),
        }
    }
}

/// One dispatcher profile the template would change.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct GrantChange {
    pub profile_id: String,
    pub label: String,
    pub account_id: String,
    pub template: String,
    pub from: GrantFlags,
    pub to: GrantFlags,
    /// Permissions the profile gains / loses, as `read`, `send`, ...
    pub gained: Vec<&'static str>,
    pub lost: Vec<&'static str>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct TemplatePreview {
    pub changes: Vec<GrantChange>,
    /// Dispatcher profiles that already match their template.
    pub unchanged: usize,
    /// Names of the profiles whose template is no longer defined; untouched.
    pub orphaned: Vec<String>,
    /// Identifies this exact set of changes; `apply` refuses a different one.
    pub fingerprint: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// This module compiles on every platform; this pins what a platform with
    /// no owner surface (Windows) shows: the "unsupported" state and nothing
    /// that could be read as a live surface.
    #[test]
    fn the_unsupported_view_is_inert_and_serializes_as_unsupported() {
        let view = OwnerSurfaceView::unsupported();
        assert_eq!(view.state, SurfaceState::Unsupported);
        assert!(!view.enabled && !view.listening);
        assert!(view.credential_id.is_none() && view.secret_path.is_none());
        assert!(view.pool.is_empty() && view.audit.rows.is_empty());
        let json = serde_json::to_value(&view).expect("serializes");
        assert_eq!(json["state"], "unsupported");
    }

    #[test]
    fn grant_flags_round_trip_through_profile_grants() {
        let flags = GrantFlags {
            read: true,
            send: false,
            attachments: true,
            message_actions: false,
            draft: true,
        };
        assert_eq!(GrantFlags::from(ProfileGrants::from(flags)), flags);
    }
}
