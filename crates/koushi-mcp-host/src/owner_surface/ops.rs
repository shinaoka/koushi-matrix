//! What the owner surface serves: the two reads here, and the five mutations in
//! `mutate`.
//!
//! `Ops` holds the data directory, the account list and the consent broker (the
//! owner-side writer of profiles). It holds no `Shared`, no dispatcher and no
//! tool route: a request that reaches the owner socket is served by this value
//! only, so there is nothing an agent handler could be tricked into calling from
//! here, and nothing on the agent path that holds an `Ops`.

use std::path::PathBuf;
use std::sync::Arc;

use koushi_mcp::wire::{ErrorCode, WireError};
use serde_json::{Value, json};

use super::store::{self, Scope, ScopeLoad};
use crate::grants::StoreStatus;
use crate::profiles;
use crate::{BridgeAccounts, ProfileGrants};

/// The only creator a stage-2 request lists. Rows the owner made, and rows
/// written before the field existed, say `owner` (or nothing) and are never
/// listed.
const DELEGATE: &str = "delegate";

/// Maximum revocation tombstones returned in one `profile/list` reply so a
/// long-lived scope cannot produce an unbounded IPC frame.
pub(super) const MAX_TOMBSTONES_LIST: usize = 64;

pub(crate) struct Ops {
    pub(super) data_dir: PathBuf,
    pub(super) accounts: Arc<dyn BridgeAccounts>,
    pub(super) broker: Arc<crate::consent::ConsentBroker>,
}

fn grants_json(grants: &ProfileGrants) -> Value {
    json!({
        "read": grants.read,
        "send": grants.send,
        "attachments": grants.attachments,
        "message_actions": grants.message_actions,
        "draft": grants.draft,
    })
}

impl Ops {
    /// What a dispatcher needs before it does anything. Nothing secret: no
    /// credential, no path, no message.
    pub(crate) fn status(&self) -> Value {
        let scope = match store::load_scope(&self.data_dir) {
            ScopeLoad::Ok(scope) => *scope,
            ScopeLoad::Missing | ScopeLoad::Unusable => Scope::default(),
        };
        let accounts = self.accounts.accounts();
        let pool: Vec<Value> = scope
            .pool
            .iter()
            .map(|(account_id, scope_rooms)| {
                let snapshot = accounts
                    .iter()
                    .find(|account| &account.id == account_id)
                    .map(|account| account.connection.snapshot());
                let mut joined: Vec<String> = snapshot
                    .as_ref()
                    .map(|snapshot| {
                        snapshot
                            .rooms
                            .iter()
                            .map(|r| r.room_id.to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                joined.sort();
                joined.dedup();
                json!({
                    "account_id": account_id,
                    "available": snapshot.is_some(),
                    "agent_account": snapshot.as_ref().is_some_and(|s| s.is_agent_account()),
                    "scope_rooms": scope_rooms,
                    "joined_rooms": joined,
                })
            })
            .collect();
        let templates = if scope.templates.is_empty() {
            store::default_templates()
        } else {
            scope.templates
        };
        json!({
            "role": "owner_surface",
            "app_version": env!("CARGO_PKG_VERSION"),
            "enabled": scope.enabled,
            "pool": pool,
            "templates": templates
                .iter()
                .map(|(name, grants)| (name.clone(), grants_json(grants)))
                .collect::<serde_json::Map<_, _>>(),
        })
    }

    /// The profiles the dispatcher created. With no creating request yet that
    /// is none, whatever the owner has made.
    pub(crate) fn profile_list(&self) -> Result<Value, WireError> {
        let loaded = profiles::load(&self.data_dir);
        if !matches!(loaded.status, StoreStatus::Ok | StoreStatus::Missing) {
            return Err(WireError::with_reason(
                ErrorCode::Internal,
                "profile_store_unusable",
                "the profile store cannot be read",
            ));
        }
        let accounts = self.accounts.accounts();
        let rows: Vec<Value> = loaded
            .store
            .profiles()
            .filter(|profile| profile.created_by() == DELEGATE)
            .map(|profile| {
                let account = accounts.iter().find(|a| a.id == profile.account_id);
                let snapshot = account.map(|account| account.connection.snapshot());
                let state = match &snapshot {
                    None => "account_unavailable",
                    Some(snapshot) if !snapshot.is_agent_account() => "not_agent_account",
                    Some(_) => "ok",
                };
                let user = profile
                    .account_id
                    .strip_prefix("account:")
                    .unwrap_or_default();
                let senders = snapshot.as_ref().and_then(|snapshot| {
                    snapshot
                        .settings
                        .values
                        .agent_accounts
                        .wake_senders_for(user)
                        .map(<[String]>::to_vec)
                });
                // Core's value, not the dispatcher's memory of what it set.
                let joined = |id: &String| {
                    snapshot.as_ref().is_some_and(|snapshot| {
                        snapshot.rooms.iter().any(|room| &room.room_id == id)
                            || snapshot.spaces.iter().any(|space| &space.space_id == id)
                    })
                };
                let own = profile.delegate_gate().unwrap_or_default();
                let rooms: Vec<Value> = own
                    .rooms
                    .iter()
                    .chain(own.spaces.iter())
                    .map(|id| json!({"room_id": id, "joined": joined(id)}))
                    .collect();
                json!({
                    "profile_id": profile.id.as_str(),
                    "label": profile.label,
                    "account_id": profile.account_id,
                    "template": profile.delegate_template(),
                    "grants": grants_json(&profile.grants),
                    "senders": senders,
                    "rooms": rooms,
                    "created_at_ms": profile.created_at_ms,
                    "socket_path": profile.socket.as_ref().map(|s| s.path.to_string_lossy()),
                    "state": state,
                })
            })
            .collect();
        let (held, tombstones, tombstones_total, tombstones_truncated): (
            Vec<String>,
            Vec<Value>,
            usize,
            bool,
        ) = match store::load_scope(&self.data_dir) {
            ScopeLoad::Ok(scope) => {
                let mut entries: Vec<store::RevocationTombstone> =
                    scope.tombstones.into_values().collect();
                entries.sort_by(|a, b| {
                    b.revoked_at_ms
                        .cmp(&a.revoked_at_ms)
                        .then_with(|| a.label.cmp(&b.label))
                });
                let total = entries.len();
                let truncated = total > MAX_TOMBSTONES_LIST;
                entries.truncate(MAX_TOMBSTONES_LIST);
                let list = entries
                    .into_iter()
                    .map(|t| {
                        json!({
                            "label": t.label,
                            "slot_account": t.slot_account,
                            "profile_id": t.profile_id,
                            "revoked_by": t.revoked_by,
                            "revoked_at_ms": t.revoked_at_ms,
                        })
                    })
                    .collect();
                (scope.held.into_iter().collect(), list, total, truncated)
            }
            _ => (Vec::new(), Vec::new(), 0, false),
        };
        Ok(json!({
            "profiles": rows,
            "held_slots": held,
            "tombstones": tombstones,
            "tombstones_total": tombstones_total,
            "tombstones_truncated": tombstones_truncated,
        }))
    }
}
