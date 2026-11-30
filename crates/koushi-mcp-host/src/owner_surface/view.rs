//! What the settings page renders about the owner surface (stage 4), and the
//! owner-only actions it offers beyond enable, disable and rotate. Rust decides
//! every fact here; React draws it.
//!
//! The delegate secret is **never** part of a view. It exists in the `0600`
//! secret file, and the one-time read of it for the owner (`read_owner_secret`)
//! is a separate call the desktop command makes only right after a fresh
//! enable or a rotation. Audit rows carry the method, outcome, reason and
//! caller, never the request's parameters, so no room, message or label is
//! drawn from them.

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::audit::{Audit, Caller, Line, MUTATIONS_FILE, Outcome, READS_FILE};
use super::store::{self, Scope, ScopeLoad};
use super::{OwnerSurfaceConfig, OwnerSurfaceError};
use crate::consent::ConsentBroker;
use crate::grants::StoreStatus;
use crate::profiles;
use crate::{BridgeAccounts, Need, ProfileGrants};

/// Rows the page shows (design D10).
const AUDIT_ROWS: usize = 50;
/// How much of the end of an audit file is read for the page.
const AUDIT_TAIL_BYTES: u64 = 256 * 1024;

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

    fn empty(state: SurfaceState) -> Self {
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

fn need_name(need: Need) -> &'static str {
    match need {
        Need::Read => "read",
        Need::Send => "send",
        Need::Attachments => "attachments",
        Need::MessageActions => "message_actions",
        Need::Draft => "draft",
    }
}

fn compute_preview(data_dir: &Path, scope: &Scope) -> Result<TemplatePreview, OwnerSurfaceError> {
    let loaded = profiles::load(data_dir);
    if !matches!(loaded.status, StoreStatus::Ok | StoreStatus::Missing) {
        return Err(OwnerSurfaceError::Io);
    }
    let mut changes = Vec::new();
    let mut unchanged = 0;
    let mut orphaned = Vec::new();
    for row in loaded.store.profiles().filter(|row| row.is_delegate()) {
        let Some(name) = row.delegate_template() else {
            orphaned.push(row.label.clone());
            continue;
        };
        let Some(target) = scope.templates.get(name) else {
            orphaned.push(row.label.clone());
            continue;
        };
        if row.grants == *target {
            unchanged += 1;
            continue;
        }
        let (mut gained, mut lost) = (Vec::new(), Vec::new());
        for need in Need::ALL {
            match (row.grants.allows(need), target.allows(need)) {
                (false, true) => gained.push(need_name(need)),
                (true, false) => lost.push(need_name(need)),
                _ => {}
            }
        }
        changes.push(GrantChange {
            profile_id: row.id.as_str().to_owned(),
            label: row.label.clone(),
            account_id: row.account_id.clone(),
            template: name.to_owned(),
            from: row.grants.into(),
            to: (*target).into(),
            gained,
            lost,
        });
    }
    changes.sort_by(|a, b| a.profile_id.cmp(&b.profile_id));
    let fingerprint = store::digest_hex(&serde_json::to_string(&changes).unwrap_or_default());
    Ok(TemplatePreview {
        changes,
        unchanged,
        orphaned,
        fingerprint,
    })
}

fn tail_lines(path: &Path) -> std::io::Result<Vec<String>> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let len = file.metadata()?.len();
    let start = len.saturating_sub(AUDIT_TAIL_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(AUDIT_TAIL_BYTES).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes);
    let mut lines = text.lines();
    if start > 0 {
        // The first line is probably cut in the middle.
        lines.next();
    }
    Ok(lines.map(str::to_owned).collect())
}

fn row_of(value: &Value) -> Option<(AuditRowView, Option<String>)> {
    let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let credential_id = text("credential_id");
    let peer_uid = value
        .get("peer")
        .and_then(|peer| peer.get("uid"))
        .and_then(Value::as_u64)
        .and_then(|uid| u32::try_from(uid).ok());
    let caller = if credential_id.is_some() {
        "dispatcher"
    } else if peer_uid.is_none() {
        "owner"
    } else {
        "unauthenticated"
    };
    Some((
        AuditRowView {
            time_ms: value.get("time_ms")?.as_u64()?,
            method: text("method")?,
            outcome: text("outcome")?,
            reason: text("reason").unwrap_or_default(),
            caller,
            credential_id,
            peer_uid,
        },
        text("op"),
    ))
}

/// The newest rows of both audit files, newest first. An `intent` line whose
/// outcome line follows is one row, not two.
fn read_audit(dir: &Path) -> AuditView {
    let mut parsed: Vec<(AuditRowView, Option<String>)> = Vec::new();
    let mut unreadable = false;
    for name in [MUTATIONS_FILE, READS_FILE] {
        match tail_lines(&dir.join(name)) {
            Ok(lines) => parsed.extend(
                lines
                    .iter()
                    .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                    .filter_map(|value| row_of(&value)),
            ),
            Err(_) => unreadable = true,
        }
    }
    // Stable: lines of one file keep their order when the time is equal.
    parsed.sort_by_key(|(row, _)| row.time_ms);
    let superseded: Vec<bool> = parsed
        .iter()
        .enumerate()
        .map(|(index, (row, op))| {
            row.outcome == "intent"
                && parsed[index + 1..].iter().any(|(later, later_op)| {
                    later.outcome != "intent"
                        && later.method == row.method
                        && (op.is_none() || op == later_op)
                })
        })
        .collect();
    let rows = parsed
        .into_iter()
        .zip(superseded)
        .filter(|(_, superseded)| !superseded)
        .map(|((row, _), _)| row)
        .rev()
        .take(AUDIT_ROWS)
        .collect();
    AuditView {
        dir: Some(dir.to_string_lossy().into_owned()),
        rows,
        unreadable,
    }
}

fn owner_line(method: &str, outcome: Outcome, reason: &'static str) -> Line {
    Line::new(Caller::owner(), method, outcome, reason, true)
}

fn record_best_effort(dir: &Path, line: &Line) {
    if Audit::new(dir).record(line).is_err() {
        super::record("audit_unavailable");
    }
}

impl ConsentBroker {
    /// The page's view of the surface. Reads the scope and the audit afresh.
    pub async fn owner_surface_view(&self, accounts: &dyn BridgeAccounts) -> OwnerSurfaceView {
        let data_dir = self.data_dir().to_owned();
        let loaded = {
            let data_dir = data_dir.clone();
            tokio::task::spawn_blocking(move || {
                let scope = store::load_scope(&data_dir);
                let profiles = profiles::load(&data_dir);
                let dispatcher = profiles
                    .store
                    .profiles()
                    .filter(|row| row.is_delegate())
                    .count();
                let extra = match &scope {
                    ScopeLoad::Ok(scope) => Some((
                        store::current_id(&scope.owner_dir),
                        store::secret_path(&scope.owner_dir).is_file(),
                        read_audit(&scope.owner_dir),
                    )),
                    _ => None,
                };
                (scope, dispatcher, extra)
            })
            .await
        };
        let snapshots: Vec<(String, koushi_state::AppState)> = accounts
            .accounts()
            .into_iter()
            .map(|account| (account.id, account.connection.snapshot()))
            .collect();
        let mut candidate_slots: Vec<CandidateSlot> = snapshots
            .iter()
            .filter(|(_, state)| state.is_agent_account())
            .map(|(id, state)| CandidateSlot {
                account_id: id.clone(),
                rooms: state
                    .rooms
                    .iter()
                    .map(|room| CandidateRoom {
                        room_id: room.room_id.to_string(),
                        name: room.display_label.clone(),
                    })
                    .collect(),
            })
            .collect();
        candidate_slots.sort_by(|a, b| a.account_id.cmp(&b.account_id));
        let mut candidate_senders: Vec<String> = snapshots
            .iter()
            .filter(|(_, state)| !state.is_agent_account())
            .filter_map(|(id, _)| id.strip_prefix("account:").map(str::to_owned))
            .collect();
        candidate_senders.sort();
        let Ok((scope, dispatcher_profiles, extra)) = loaded else {
            return OwnerSurfaceView::empty(SurfaceState::Unusable);
        };
        let mut view = match scope {
            ScopeLoad::Missing => OwnerSurfaceView::empty(SurfaceState::Off),
            ScopeLoad::Unusable => OwnerSurfaceView::empty(SurfaceState::Unusable),
            ScopeLoad::Ok(scope) => {
                let (credential_id, secret_present, audit) =
                    extra.unwrap_or((None, false, read_audit(&scope.owner_dir)));
                let pool = scope
                    .pool
                    .iter()
                    .map(|(account_id, rooms)| {
                        let state = snapshots
                            .iter()
                            .find(|(id, _)| id == account_id)
                            .map(|(_, state)| state);
                        PoolSlotView {
                            account_id: account_id.clone(),
                            available: state.is_some(),
                            agent_account: state.is_some_and(|state| state.is_agent_account()),
                            scope_rooms: rooms.clone(),
                            held: scope.held.contains(account_id),
                        }
                    })
                    .collect();
                let templates = if scope.templates.is_empty() {
                    store::default_templates()
                } else {
                    scope.templates.clone()
                };
                let listening = scope.enabled
                    && self
                        .owner_surface()
                        .is_some_and(|surface| surface.is_bound());
                OwnerSurfaceView {
                    state: if scope.enabled {
                        SurfaceState::On
                    } else {
                        SurfaceState::Disabled
                    },
                    enabled: scope.enabled,
                    listening,
                    secret_path: (credential_id.is_some() && secret_present).then(|| {
                        store::secret_path(&scope.owner_dir)
                            .to_string_lossy()
                            .into_owned()
                    }),
                    credential_id,
                    socket_path: Some(
                        scope
                            .owner_dir
                            .join(store::SOCKET_NAME)
                            .to_string_lossy()
                            .into_owned(),
                    ),
                    pool,
                    templates: templates
                        .into_iter()
                        .map(|(name, grants)| (name, grants.into()))
                        .collect(),
                    sender_ceiling: scope.sender_ceiling.clone(),
                    socket_group: scope.socket_group,
                    socket_root: scope
                        .socket_root
                        .as_ref()
                        .map(|path| path.to_string_lossy().into_owned()),
                    held_slots: scope.held.iter().cloned().collect(),
                    dispatcher_profiles,
                    audit,
                    candidate_slots: Vec::new(),
                    candidate_senders: Vec::new(),
                }
            }
        };
        view.candidate_slots = candidate_slots;
        view.candidate_senders = candidate_senders;
        view.dispatcher_profiles = dispatcher_profiles;
        view
    }

    /// The stored scope as an enable config, so an edit from the page changes
    /// the pool, ceiling, templates and group and keeps what it does not show
    /// (the directory, the peer uids, the socket root).
    pub async fn owner_surface_config(&self) -> Option<OwnerSurfaceConfig> {
        let data_dir = self.data_dir().to_owned();
        let scope = tokio::task::spawn_blocking(move || store::load_scope(&data_dir))
            .await
            .ok()?;
        let ScopeLoad::Ok(scope) = scope else {
            return None;
        };
        Some(OwnerSurfaceConfig {
            pool: scope.pool,
            templates: scope.templates,
            owner_dir: Some(scope.owner_dir),
            allowed_peer_uids: scope.allowed_peer_uids,
            sender_ceiling: scope.sender_ceiling,
            socket_root: scope.socket_root,
            socket_group: scope.socket_group,
        })
    }

    /// The delegate credential id in force, if any.
    pub async fn owner_credential_id(&self) -> Option<String> {
        let data_dir = self.data_dir().to_owned();
        tokio::task::spawn_blocking(move || match store::load_scope(&data_dir) {
            ScopeLoad::Ok(scope) => store::current_id(&scope.owner_dir),
            _ => None,
        })
        .await
        .ok()
        .flatten()
    }

    /// Reads the delegate secret out of its `0600` file, for the owner to see
    /// **once**, right after a fresh enable or a rotation. The caller hands it
    /// to the owner's window and keeps it nowhere else.
    pub async fn read_owner_secret(&self) -> Option<String> {
        let data_dir = self.data_dir().to_owned();
        tokio::task::spawn_blocking(move || match store::load_scope(&data_dir) {
            ScopeLoad::Ok(scope) => std::fs::read_to_string(store::secret_path(&scope.owner_dir))
                .ok()
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty()),
            _ => None,
        })
        .await
        .ok()
        .flatten()
    }

    /// Deletes the delegate credential and its secret file (owner path). The
    /// surface is switched off first, so nothing authenticates against a
    /// half-removed credential. The scope, the holds and the audit stay: a
    /// hold is the owner's decision and the audit is the record. Profiles
    /// already created are not revoked.
    pub async fn remove_owner_credential(&self) -> Result<(), OwnerSurfaceError> {
        self.disable_owner_surface().await?;
        let _writer = self.owner_writer().await;
        let data_dir = self.data_dir().to_owned();
        tokio::task::spawn_blocking(move || -> Result<(), OwnerSurfaceError> {
            let ScopeLoad::Ok(scope) = store::load_scope(&data_dir) else {
                return Ok(());
            };
            let audit = Audit::new(&scope.owner_dir);
            audit
                .record(&owner_line("owner/remove", Outcome::Intent, "intent"))
                .map_err(|_| OwnerSurfaceError::AuditUnavailable)?;
            store::remove_credential(&scope.owner_dir).map_err(|_| OwnerSurfaceError::Io)?;
            record_best_effort(
                &scope.owner_dir,
                &owner_line("owner/remove", Outcome::Granted, "ok"),
            );
            Ok(())
        })
        .await
        .map_err(|_| OwnerSurfaceError::Io)?
    }

    /// Revokes every dispatcher-created profile and holds each slot (owner
    /// path, D17): the one-click answer to "I lost trust in the dispatcher".
    /// It does not stop on a profile that fails; it returns how many it
    /// revoked. Revoke is the emergency action, so an audit line that cannot
    /// be written does not stop it.
    pub async fn revoke_all_dispatcher_profiles(&self) -> Result<usize, OwnerSurfaceError> {
        let data_dir = self.data_dir().to_owned();
        let ids = {
            let data_dir = data_dir.clone();
            tokio::task::spawn_blocking(move || {
                let loaded = profiles::load(&data_dir);
                loaded
                    .store
                    .profiles()
                    .filter(|row| row.is_delegate())
                    .map(|row| row.id.clone())
                    .collect::<Vec<_>>()
            })
            .await
            .map_err(|_| OwnerSurfaceError::Io)?
        };
        let mut revoked = 0;
        let mut failed = false;
        for id in &ids {
            match self.revoke_profile(id).await {
                Ok(true) => revoked += 1,
                Ok(false) => {}
                Err(_) => failed = true,
            }
        }
        let outcome = if failed {
            Outcome::Failed
        } else {
            Outcome::Granted
        };
        let reason = if failed { "io" } else { "ok" };
        let _ = tokio::task::spawn_blocking(move || {
            if let ScopeLoad::Ok(scope) = store::load_scope(&data_dir) {
                let mut line = owner_line("owner/revoke_all", outcome, reason);
                line.detail = Some(serde_json::json!({"revoked": revoked}));
                record_best_effort(&scope.owner_dir, &line);
            }
        })
        .await;
        if failed {
            Err(OwnerSurfaceError::Io)
        } else {
            Ok(revoked)
        }
    }

    /// What applying the templates would change, without changing anything.
    pub async fn preview_owner_template(&self) -> Result<TemplatePreview, OwnerSurfaceError> {
        let data_dir = self.data_dir().to_owned();
        tokio::task::spawn_blocking(move || match store::load_scope(&data_dir) {
            ScopeLoad::Ok(scope) => compute_preview(&data_dir, &scope),
            _ => Err(OwnerSurfaceError::ScopeUnusable),
        })
        .await
        .map_err(|_| OwnerSurfaceError::Io)?
    }

    /// Sets each dispatcher profile's grants to its template's, but only if
    /// what would change is exactly what the owner was shown (`fingerprint`):
    /// otherwise `Stale`, and nothing is written. Audited before the effect.
    /// Returns how many profiles changed.
    pub async fn apply_owner_template(
        &self,
        fingerprint: &str,
    ) -> Result<usize, OwnerSurfaceError> {
        let _writer = self.owner_writer().await;
        let data_dir = self.data_dir().to_owned();
        let fingerprint = fingerprint.to_owned();
        let applied =
            tokio::task::spawn_blocking(move || -> Result<Vec<String>, OwnerSurfaceError> {
                let ScopeLoad::Ok(scope) = store::load_scope(&data_dir) else {
                    return Err(OwnerSurfaceError::ScopeUnusable);
                };
                let preview = compute_preview(&data_dir, &scope)?;
                if preview.fingerprint != fingerprint {
                    return Err(OwnerSurfaceError::Stale);
                }
                if preview.changes.is_empty() {
                    return Ok(Vec::new());
                }
                let audit = Audit::new(&scope.owner_dir);
                let mut intent = owner_line("owner/apply_template", Outcome::Intent, "intent");
                intent.detail = Some(serde_json::json!({"profiles": preview.changes.len()}));
                audit
                    .record(&intent)
                    .map_err(|_| OwnerSurfaceError::AuditUnavailable)?;
                let mut done = Vec::new();
                let mut failed = false;
                for change in &preview.changes {
                    let Some(id) = crate::consent::ProfileId::parse(&change.profile_id) else {
                        continue;
                    };
                    match profiles::set_grants(&data_dir, &id, change.to.into()) {
                        Ok(()) => done.push(change.profile_id.clone()),
                        Err(_) => failed = true,
                    }
                }
                let mut line = owner_line(
                    "owner/apply_template",
                    if failed {
                        Outcome::Failed
                    } else {
                        Outcome::Granted
                    },
                    if failed { "io" } else { "ok" },
                );
                line.detail = Some(serde_json::json!({"profiles": done.len()}));
                record_best_effort(&scope.owner_dir, &line);
                if failed {
                    return Err(OwnerSurfaceError::Io);
                }
                Ok(done)
            })
            .await
            .map_err(|_| OwnerSurfaceError::Io)??;
        // A grant change is read afresh by the next request; the settings page
        // list is republished by the caller's refresh.
        Ok(applied.len())
    }
}
