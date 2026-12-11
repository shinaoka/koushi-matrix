//! The owner's own path: enabling and disabling the surface. Host API only;
//! nothing on the owner socket or the agent IPC reaches it.

use super::audit::{Audit, Caller, Line, Outcome};
use super::store::{self, Scope, ScopeLoad};
use super::{CreatedOwnerSurface, OwnerSurfaceConfig, OwnerSurfaceError, SUN_PATH_LIMIT};
use crate::consent::ConsentBroker;

fn mutation(method: &str, outcome: Outcome, reason: &'static str) -> Line {
    Line::new(Caller::owner(), method, outcome, reason, true)
}

impl ConsentBroker {
    /// Switches the owner surface on (owner path). Writes the scope, creates
    /// the delegate credential if there is none (its secret goes once to a
    /// `0600` file) and, when a bridge is running, binds `owner.sock`. It
    /// creates no profile and changes no grant, setting or account. Enabling
    /// again with the same credential keeps it.
    pub async fn enable_owner_surface(
        &self,
        config: OwnerSurfaceConfig,
    ) -> Result<CreatedOwnerSurface, OwnerSurfaceError> {
        let _writer = self.owner_writer().await;
        let data_dir = self.data_dir().to_owned();
        let owner_dir = config
            .owner_dir
            .clone()
            .unwrap_or_else(|| store::scope_dir(&data_dir));
        if !owner_dir.is_absolute() {
            return Err(OwnerSurfaceError::InvalidOwnerDir);
        }
        // Before anything is created: a path that cannot be bound is refused
        // here, not at the first connection.
        super::check_socket_path(&owner_dir, SUN_PATH_LIMIT)?;
        let previous_scope = {
            let data_dir = data_dir.clone();
            tokio::task::spawn_blocking(move || store::load_scope(&data_dir))
                .await
                .map_err(|_| OwnerSurfaceError::Io)?
        };
        let (held, tombstones) = match previous_scope {
            ScopeLoad::Ok(previous) => (previous.held, previous.tombstones),
            ScopeLoad::Missing => (Default::default(), Default::default()),
            ScopeLoad::Unusable => return Err(OwnerSurfaceError::ScopeUnusable),
        };
        let scope = Scope {
            enabled: true,
            pool: config.pool.clone(),
            templates: if config.templates.is_empty() {
                store::default_templates()
            } else {
                config.templates.clone()
            },
            owner_dir: owner_dir.clone(),
            allowed_peer_uids: config.allowed_peer_uids.clone(),
            sender_ceiling: config.sender_ceiling.clone(),
            // Enabling again keeps the owner's holds and revocation tombstones:
            // both are durable decisions that a re-enable must not quietly lift.
            held,
            tombstones,
            socket_root: config.socket_root.clone(),
            socket_group: config.socket_group,
        };
        let prepared = {
            let (data_dir, owner_dir, scope) = (data_dir.clone(), owner_dir.clone(), scope.clone());
            tokio::task::spawn_blocking(move || -> Result<String, OwnerSurfaceError> {
                if matches!(store::load_scope(&data_dir), ScopeLoad::Unusable) {
                    return Err(OwnerSurfaceError::ScopeUnusable);
                }
                store::ensure_private_dir(&store::scope_dir(&data_dir))
                    .and_then(|()| store::ensure_private_dir(&owner_dir))
                    .map_err(|_| OwnerSurfaceError::Io)?;
                let credential_id =
                    store::ensure_credential(&owner_dir).map_err(|_| OwnerSurfaceError::Io)?;
                // The intent line comes before the effect: a mutation that
                // cannot be audited does not happen.
                Audit::new(&owner_dir)
                    .record(&mutation("owner/enable", Outcome::Intent, "intent"))
                    .map_err(|_| OwnerSurfaceError::AuditUnavailable)?;
                store::write_scope(&data_dir, &scope).map_err(|_| OwnerSurfaceError::Io)?;
                Ok(credential_id)
            })
            .await
            .map_err(|_| OwnerSurfaceError::Io)??
        };
        let listening = match self.owner_surface() {
            Some(surface) => match surface.bind(&owner_dir, &config.allowed_peer_uids) {
                Ok(()) => true,
                Err(error) => {
                    let (data_dir, owner_dir) = (data_dir.clone(), owner_dir.clone());
                    let mut off = scope.clone();
                    off.enabled = false;
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = store::write_scope(&data_dir, &off);
                        let _ = Audit::new(&owner_dir).record(&mutation(
                            "owner/enable",
                            Outcome::Refused,
                            "bind_failed",
                        ));
                    })
                    .await;
                    return Err(error);
                }
            },
            None => false,
        };
        {
            let owner_dir = owner_dir.clone();
            let _ = tokio::task::spawn_blocking(move || {
                Audit::new(&owner_dir).record(&mutation("owner/enable", Outcome::Granted, "ok"))
            })
            .await;
        }
        Ok(CreatedOwnerSurface {
            credential_id: prepared,
            secret_path: store::secret_path(&owner_dir),
            socket_path: owner_dir.join(store::SOCKET_NAME),
            listening,
        })
    }

    /// Switches the surface off (owner path): the switch is written, the
    /// listener is unbound and the socket file removed, and open connections
    /// get one `surface_off` error. The credential, scope and audit stay, so
    /// switching on again is one step. Profiles already created are not
    /// revoked. Returns whether the surface was on.
    ///
    /// Off must not depend on a writable disk beyond the switch, so an audit
    /// line that cannot be written is reported through diagnostics and does
    /// not stop it.
    pub async fn disable_owner_surface(&self) -> Result<bool, OwnerSurfaceError> {
        let _writer = self.owner_writer().await;
        let data_dir = self.data_dir().to_owned();
        let owner_dir = {
            let data_dir = data_dir.clone();
            tokio::task::spawn_blocking(
                move || -> Result<Option<std::path::PathBuf>, OwnerSurfaceError> {
                    match store::load_scope(&data_dir) {
                        ScopeLoad::Missing => Ok(None),
                        ScopeLoad::Unusable => Err(OwnerSurfaceError::ScopeUnusable),
                        ScopeLoad::Ok(mut scope) if scope.enabled => {
                            scope.enabled = false;
                            store::write_scope(&data_dir, &scope)
                                .map_err(|_| OwnerSurfaceError::Io)?;
                            Ok(Some(scope.owner_dir))
                        }
                        ScopeLoad::Ok(_) => Ok(None),
                    }
                },
            )
            .await
            .map_err(|_| OwnerSurfaceError::Io)??
        };
        if let Some(surface) = self.owner_surface() {
            surface.unbind().await;
        }
        let Some(owner_dir) = owner_dir else {
            return Ok(false);
        };
        let _ = tokio::task::spawn_blocking(move || {
            if Audit::new(&owner_dir)
                .record(&mutation("owner/disable", Outcome::Granted, "ok"))
                .is_err()
            {
                crate::owner_surface::record("audit_unavailable");
            }
        })
        .await;
        Ok(true)
    }

    /// Replaces the delegate credential (owner path) with a 60 s overlap window
    /// (#2191): `delegate.json` is updated first (via atomic rename) with the
    /// new verifier and the previous verifier kept valid for 60 s, then
    /// `delegate.secret` is replaced (via atomic rename) so a dispatcher
    /// mid-request or re-reading the secret file is not cut off and cannot read
    /// a new secret before its verifier exists. During the 60 s overlap both
    /// credentials share one 60 req/min budget. Once the 60 s overlap elapses,
    /// new hellos on the old secret are refused and live connections on it
    /// close at their next request with `credential_rotated`. The profiles it
    /// created stay (ownership is `created_by`, not a credential id). Audited
    /// before and after.
    pub async fn rotate_owner_credential(&self) -> Result<CreatedOwnerSurface, OwnerSurfaceError> {
        let _writer = self.owner_writer().await;
        let data_dir = self.data_dir().to_owned();
        let now_ms = self.owner_now_ms();
        let scope = {
            let data_dir = data_dir.clone();
            tokio::task::spawn_blocking(move || store::load_scope(&data_dir))
                .await
                .map_err(|_| OwnerSurfaceError::Io)?
        };
        let scope = match scope {
            ScopeLoad::Ok(scope) => scope,
            ScopeLoad::Missing => return Err(OwnerSurfaceError::Io),
            ScopeLoad::Unusable => return Err(OwnerSurfaceError::ScopeUnusable),
        };
        let owner_dir = scope.owner_dir.clone();
        let dir = owner_dir.clone();
        let (old_id, new_id) = tokio::task::spawn_blocking(
            move || -> Result<(Option<String>, String), OwnerSurfaceError> {
                let audit = Audit::new(&dir);
                audit
                    .record(&mutation("owner/rotate", Outcome::Intent, "intent"))
                    .map_err(|_| OwnerSurfaceError::AuditUnavailable)?;
                match store::rotate_credential_at(&dir, now_ms, store::ROTATION_OVERLAP_MS) {
                    Ok((old, new)) => {
                        let mut line =
                            mutation("owner/rotate", Outcome::Granted, "credential_rotated");
                        line.detail = Some(
                            serde_json::json!({"old_credential_id": old, "new_credential_id": new}),
                        );
                        if audit.record(&line).is_err() {
                            crate::owner_surface::record("audit_unavailable");
                        }
                        Ok((old, new))
                    }
                    Err(_) => {
                        let _ = audit.record(&mutation("owner/rotate", Outcome::Failed, "io"));
                        Err(OwnerSurfaceError::Io)
                    }
                }
            },
        )
        .await
        .map_err(|_| OwnerSurfaceError::Io)??;
        let surface = self.owner_surface();
        if let (Some(surface), Some(old_id)) = (surface.as_ref(), old_id.as_deref()) {
            surface
                .on_credential_rotated(old_id, &new_id, &owner_dir)
                .await;
        }
        Ok(CreatedOwnerSurface {
            credential_id: new_id,
            secret_path: store::secret_path(&owner_dir),
            socket_path: owner_dir.join(store::SOCKET_NAME),
            listening: surface.is_some(),
        })
    }

    /// Releases a slot held by an owner revoke (owner path), so the dispatcher
    /// may `create` for it again. Audited. Returns whether it was held.
    pub async fn release_owner_slot(&self, account_id: &str) -> Result<bool, OwnerSurfaceError> {
        let _writer = self.owner_writer().await;
        let data_dir = self.data_dir().to_owned();
        let account_id = account_id.to_owned();
        tokio::task::spawn_blocking(move || -> Result<bool, OwnerSurfaceError> {
            let ScopeLoad::Ok(scope) = store::load_scope(&data_dir) else {
                return Err(OwnerSurfaceError::ScopeUnusable);
            };
            let released = store::set_held(&data_dir, &account_id, false)
                .map_err(|_| OwnerSurfaceError::Io)?;
            if released {
                let mut line = mutation("owner/release", Outcome::Granted, "ok");
                line.detail = Some(serde_json::json!({"slot_account": account_id}));
                if Audit::new(&scope.owner_dir).record(&line).is_err() {
                    crate::owner_surface::record("audit_unavailable");
                }
            }
            Ok(released)
        })
        .await
        .map_err(|_| OwnerSurfaceError::Io)?
    }

    /// Clears a revocation tombstone for `label` (owner-only path, D17/#2191),
    /// allowing the dispatcher to `create` a profile with that label again.
    /// Host API only: never exposed on `owner.sock` or agent IPC. Audited to
    /// `audit-mutations.jsonl` as `owner/clear_tombstone` before and after.
    /// Returns whether a tombstone existed for `label`.
    pub async fn clear_owner_tombstone(&self, label: &str) -> Result<bool, OwnerSurfaceError> {
        let _writer = self.owner_writer().await;
        let data_dir = self.data_dir().to_owned();
        let canonical = crate::profiles::canonical_label(label);
        tokio::task::spawn_blocking(move || -> Result<bool, OwnerSurfaceError> {
            let ScopeLoad::Ok(scope) = store::load_scope(&data_dir) else {
                return Err(OwnerSurfaceError::ScopeUnusable);
            };
            if !scope.tombstones.contains_key(&canonical) {
                return Ok(false);
            }
            let audit = Audit::new(&scope.owner_dir);
            let mut intent = mutation("owner/clear_tombstone", Outcome::Intent, "intent");
            intent.detail = Some(serde_json::json!({"label": canonical}));
            audit
                .record(&intent)
                .map_err(|_| OwnerSurfaceError::AuditUnavailable)?;
            match store::clear_tombstone(&data_dir, &canonical) {
                Ok(cleared) => {
                    let mut line = mutation("owner/clear_tombstone", Outcome::Granted, "ok");
                    line.detail = Some(serde_json::json!({"label": canonical}));
                    if audit.record(&line).is_err() {
                        crate::owner_surface::record("audit_unavailable");
                    }
                    Ok(cleared)
                }
                Err(_) => {
                    let _ = audit.record(&mutation("owner/clear_tombstone", Outcome::Failed, "io"));
                    Err(OwnerSurfaceError::Io)
                }
            }
        })
        .await
        .map_err(|_| OwnerSurfaceError::Io)?
    }

    /// Runs the owner surface's recovery sweep now (the sweeper runs it on
    /// every tick). For the tests, which cannot wait for a tick.
    #[doc(hidden)]
    pub async fn sweep_owner_surface(&self) {
        if let Some(surface) = self.owner_surface() {
            surface.sweep_orphans().await;
        }
    }
}
