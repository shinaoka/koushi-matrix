//! What the owner surface can do: read two things.
//!
//! `Ops` holds the data directory and the account list and nothing else: no
//! `Shared`, no broker, no dispatcher, no consent path. A request that reaches
//! the owner socket is served by this value only, so there is nothing an agent
//! handler could be tricked into calling from here, and nothing here that can
//! change state.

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

pub(crate) struct Ops {
    pub(super) data_dir: PathBuf,
    pub(super) accounts: Arc<dyn BridgeAccounts>,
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
            ScopeLoad::Ok(scope) => scope,
            ScopeLoad::Missing | ScopeLoad::Unusable => Scope {
                enabled: false,
                pool: Default::default(),
                templates: Default::default(),
                owner_dir: PathBuf::new(),
                allowed_peer_uids: Vec::new(),
            },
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
                let state = match accounts.iter().find(|a| a.id == profile.account_id) {
                    None => "account_unavailable",
                    Some(account) if !account.connection.snapshot().is_agent_account() => {
                        "not_agent_account"
                    }
                    Some(_) => "ok",
                };
                json!({
                    "profile_id": profile.id.as_str(),
                    "label": profile.label,
                    "account_id": profile.account_id,
                    "grants": grants_json(&profile.grants),
                    "created_at_ms": profile.created_at_ms,
                    "socket_path": profile.socket.as_ref().map(|s| s.path.to_string_lossy()),
                    "state": state,
                })
            })
            .collect();
        Ok(json!({"profiles": rows}))
    }
}
