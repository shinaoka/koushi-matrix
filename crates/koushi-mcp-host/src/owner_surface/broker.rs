//! The owner's own path: enabling and disabling the surface. Host API only;
//! nothing on the owner socket or the agent IPC reaches it.

use super::audit::{Audit, Caller, Line, Outcome};
use super::store::{self, Scope, ScopeLoad};
use super::{CreatedOwnerSurface, OwnerSurfaceConfig, OwnerSurfaceError, SUN_PATH_LIMIT};
use crate::consent::ConsentBroker;

fn mutation(method: &str, outcome: Outcome, reason: &'static str) -> Line {
    Line {
        caller: Caller::owner(),
        method: method.to_owned(),
        outcome,
        reason,
        mutation: true,
    }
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
}
