//! The five mutating requests (owner-surface design, stage 3).
//!
//! Each one is validated against the owner's `scope.json` and the live account
//! snapshots, then applied in a fixed order with an `intent` audit line before
//! the effect and an outcome line after it. The owner's rules hold here, not in
//! the dispatcher's good behaviour:
//!
//! - **Born restricted, by ordering (D6).** `create` writes the account's
//!   sender list first (restrictive and harmless when orphaned), then the
//!   profile row, which already carries `delegate_rooms` and is the commit
//!   point, then binds the socket. Every state in between is closed, the sweep
//!   removes an orphan list, and a failure after the first step fails the
//!   request instead of leaving a half-made profile.
//! - **One live profile per slot (I5)**, decided under the broker's writer lock
//!   and again inside the profile store lock.
//! - **Narrow, never widen.** A sender must be inside the template's live
//!   ceiling; rooms inside the account's scope and joined; `all` is not an
//!   allowed wake policy; there is no grant field in any request.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use koushi_mcp::wire::{ErrorCode, WireError};
use koushi_state::{
    AgentRoomWakePatch, AgentWakeSendersPatch, AppState, RoomWakePolicy, SettingsPatch,
    SettingsPatchScope,
};
use serde_json::{Value, json};

use super::audit::{Audit, Caller, Line, Outcome};
use super::ops::Ops;
use super::request::{
    CreateParams, Request, RevokeParams, SetRoomsParams, SetSendersParams, SetWakeParams,
};
use super::store::{self, Scope, ScopeLoad};
use crate::BridgeAccount;
use crate::allowed_rooms::AllowedRooms;
use crate::profiles::{self, DelegateSpec, ProfileError};
use crate::subject::ProfileId;

const MAX_LIST: usize = 64;

/// What a request does once the writer lock is released.
enum After {
    Nothing,
    Refresh,
    Revoked,
    /// Bind the new profile's socket; undo the create if that fails.
    Bind {
        id: ProfileId,
        slot: String,
    },
}

type Done = Result<(Value, After), Refuse>;

/// A refusal: a closed reason token, never prose that carries private data.
#[derive(Debug)]
pub(super) struct Refuse {
    code: ErrorCode,
    reason: &'static str,
    message: &'static str,
}

impl Refuse {
    fn policy(reason: &'static str, message: &'static str) -> Self {
        Self {
            code: ErrorCode::NotPermitted,
            reason,
            message,
        }
    }

    fn invalid(reason: &'static str, message: &'static str) -> Self {
        Self {
            code: ErrorCode::Unsupported,
            reason,
            message,
        }
    }

    fn conflict(reason: &'static str, message: &'static str) -> Self {
        Self {
            code: ErrorCode::Conflict,
            reason,
            message,
        }
    }

    fn unavailable(reason: &'static str) -> Self {
        Self {
            code: ErrorCode::Internal,
            reason,
            message: "the request could not be completed",
        }
    }

    pub(super) fn audit_unavailable() -> Self {
        Self::unavailable("audit_unavailable")
    }

    pub(super) fn into_wire(self) -> WireError {
        WireError::with_reason(self.code, self.reason, self.message)
    }
}

/// One mutation's audit trail: an `intent` line before the effect, an outcome
/// line after it, tied by `op`. A request refused before it reaches the effect
/// has only a refusal line.
pub(super) struct Journal {
    audit: Arc<Audit>,
    caller: Caller,
    method: String,
    op: String,
    detail: std::sync::Mutex<Option<Value>>,
    intent_written: AtomicBool,
}

impl Journal {
    pub(super) fn new(audit: Arc<Audit>, caller: Caller, method: &str) -> Self {
        let mut bytes = [0u8; 8];
        let _ = crate::endpoint::fill_random(&mut bytes);
        Self {
            audit,
            caller,
            method: method.to_owned(),
            op: bytes.iter().map(|b| format!("{b:02x}")).collect(),
            detail: std::sync::Mutex::new(None),
            intent_written: AtomicBool::new(false),
        }
    }

    fn set_detail(&self, detail: Value) {
        *self
            .detail
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(detail);
    }

    fn line(&self, outcome: Outcome, reason: &'static str) -> Line {
        let mut line = Line::new(self.caller.clone(), &self.method, outcome, reason, true);
        line.op = Some(self.op.clone());
        line.detail = self
            .detail
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        line
    }

    async fn write(&self, line: Line) -> bool {
        let audit = Arc::clone(&self.audit);
        tokio::task::spawn_blocking(move || audit.record(&line))
            .await
            .is_ok_and(|result| result.is_ok())
    }

    /// Writes the `intent` line. When it cannot be written a mutation does not
    /// happen (`require`), except `revoke`, which goes ahead and reports.
    async fn intent(&self, require: bool) -> Result<(), Refuse> {
        let written = self.write(self.line(Outcome::Intent, "intent")).await;
        if written {
            self.intent_written.store(true, Ordering::SeqCst);
            return Ok(());
        }
        loud("audit_unavailable");
        if require {
            Err(Refuse::audit_unavailable())
        } else {
            Ok(())
        }
    }

    /// Records an intermediate audit note (e.g. a partial failure during an
    /// emergency revoke) under the same `op`.
    async fn note(&self, outcome: Outcome, reason: &'static str) {
        if !self.write(self.line(outcome, reason)).await {
            loud("audit_unavailable");
        }
    }

    /// The outcome line. Returns whether a line was written.
    pub(super) async fn finish(&self, result: &Result<Value, Refuse>) -> bool {
        let intent = self.intent_written.load(Ordering::SeqCst);
        let line = match result {
            Ok(_) => self.line(Outcome::Granted, "ok"),
            Err(refuse) if intent => self.line(Outcome::Failed, refuse.reason),
            Err(refuse) => self.line(Outcome::Refused, refuse.reason),
        };
        let written = self.write(line).await;
        if !written {
            loud("audit_unavailable");
        }
        written
    }
}

fn loud(reason: &'static str) {
    koushi_diagnostics::record(
        koushi_diagnostics::DiagnosticEvent::new(
            koushi_diagnostics::DiagnosticLevel::Warn,
            "mcp.owner_surface",
            "audit",
        )
        .field(koushi_diagnostics::DiagnosticField::token("reason", reason)),
    );
}

fn user_id(account_id: &str) -> Option<&str> {
    account_id.strip_prefix("account:")
}

fn canonical(list: &[String]) -> Vec<String> {
    let mut out: Vec<String> = list.iter().map(|s| s.trim().to_owned()).collect();
    out.sort();
    out.dedup();
    out
}

/// Submits one typed settings patch to Core through the account's connection.
async fn submit(account: &BridgeAccount, patch: SettingsPatch) -> bool {
    let request_id = account.connection.next_request_id();
    account
        .connection
        .command_with_admission(koushi_protocol::CoreCommand::App(
            koushi_protocol::AppCommand::UpdateSettings { request_id, patch },
        ))
        .await
        .is_ok()
}

fn patch() -> SettingsPatch {
    SettingsPatch {
        scope: Some(SettingsPatchScope::App),
        ..SettingsPatch::default()
    }
}

/// Sets (`Some`) or clears (`None`) the account's sender list and clears every
/// wake override it has: the lifecycle reset of `create` and of a revoke (I4).
/// The sender list goes first, because it is the restrictive one.
pub(super) async fn reset_account_lists(
    account: &BridgeAccount,
    senders: Option<Vec<String>>,
) -> bool {
    let Some(user) = user_id(&account.id) else {
        return false;
    };
    let overrides: Vec<String> = account
        .connection
        .snapshot()
        .settings
        .values
        .agent_accounts
        .room_wake
        .get(user)
        .map(|rooms| rooms.keys().cloned().collect())
        .unwrap_or_default();
    let mut ok = submit(
        account,
        SettingsPatch {
            agent_wake_senders: Some(AgentWakeSendersPatch {
                user_id: user.to_owned(),
                senders,
            }),
            ..patch()
        },
    )
    .await;
    for room_id in overrides {
        ok &= submit(
            account,
            SettingsPatch {
                agent_room_wake: Some(AgentRoomWakePatch {
                    user_id: user.to_owned(),
                    room_id,
                    policy: RoomWakePolicy::default(),
                }),
                ..patch()
            },
        )
        .await;
    }
    ok
}

/// Whether the account has either per-account list.
pub(super) fn has_lists(state: &AppState, user: &str) -> bool {
    let agent = &state.settings.values.agent_accounts;
    agent.wake_senders_for(user).is_some() || agent.room_wake.contains_key(user)
}

impl Ops {
    async fn enabled_scope(&self) -> Result<Scope, Refuse> {
        let data_dir = self.data_dir.clone();
        match tokio::task::spawn_blocking(move || store::load_scope(&data_dir)).await {
            Ok(ScopeLoad::Ok(scope)) if scope.enabled => Ok(*scope),
            _ => Err(Refuse::policy(
                "surface_off",
                "the owner surface is not switched on",
            )),
        }
    }

    pub(super) async fn mutate(
        &self,
        request: Request,
        journal: &Journal,
    ) -> Result<Value, Refuse> {
        // The writer lock orders every owner-side write: a create, a revoke
        // and the sweep cannot interleave, and the slot hold written by an
        // owner revoke is seen by a create that starts after it. What takes the
        // lock itself (a refresh, the socket binding) runs after it is dropped.
        let guard = self.broker.owner_writer().await;
        let done = match self.enabled_scope().await {
            Err(refuse) => Err(refuse),
            Ok(scope) => match request {
                Request::Create(p) => self.create(&scope, p, journal).await,
                Request::SetSenders(p) => self.set_senders(&scope, p, journal).await,
                Request::SetRooms(p) => self.set_rooms(&scope, p, journal).await,
                Request::SetWake(p) => self.set_wake(&scope, p, journal).await,
                Request::Revoke(p) => self.revoke(p, journal).await,
                Request::Status | Request::ProfileList => Err(Refuse::invalid(
                    "not_in_owner_surface",
                    "this request is not a mutation",
                )),
            },
        };
        drop(guard);
        let (value, after) = done?;
        match after {
            After::Nothing => {}
            After::Refresh => self.broker.refresh_profiles(self.accounts.as_ref()).await,
            After::Revoked => {
                self.broker.refresh_profiles(self.accounts.as_ref()).await;
                self.broker.reconcile_sockets().await;
            }
            After::Bind { id, slot } => {
                self.broker.refresh_profiles(self.accounts.as_ref()).await;
                // Step 3. A socket that cannot be bound is no use: the profile
                // is not kept, and step 1's list goes with it.
                if self.broker.reconcile_sockets().await.contains(&id) {
                    {
                        let _writer = self.broker.owner_writer().await;
                        let _ = self.broker.revoke_delegate_unlocked(&id).await;
                        if let Some(slot) = self.account(&slot) {
                            let _ = reset_account_lists(&slot, None).await;
                        }
                    }
                    self.broker.refresh_profiles(self.accounts.as_ref()).await;
                    self.broker.reconcile_sockets().await;
                    return Err(Refuse::unavailable("socket_unavailable"));
                }
            }
        }
        Ok(value)
    }

    async fn load_profiles(&self) -> Result<profiles::Loaded, Refuse> {
        let data_dir = self.data_dir.clone();
        let loaded = tokio::task::spawn_blocking(move || profiles::load(&data_dir))
            .await
            .map_err(|_| Refuse::unavailable("profile_store_unusable"))?;
        if loaded.writable() {
            Ok(loaded)
        } else {
            Err(Refuse::unavailable("profile_store_unusable"))
        }
    }

    /// A delegate row by id. A foreign (owner-created) row and an unknown id
    /// are the same answer.
    async fn delegate_row(&self, profile_id: &str) -> Result<profiles::Profile, Refuse> {
        let unknown = || Refuse::policy("unknown_profile", "no such profile");
        let id = ProfileId::parse(profile_id).ok_or_else(unknown)?;
        let loaded = self.load_profiles().await?;
        loaded
            .store
            .find(&id)
            .filter(|row| row.is_delegate())
            .cloned()
            .ok_or_else(unknown)
    }

    fn account(&self, account_id: &str) -> Option<BridgeAccount> {
        self.accounts
            .accounts()
            .into_iter()
            .find(|account| account.id == account_id)
    }

    /// The live sender ceiling (I1): the template's list, the user currently
    /// signed in on this host, not the owner's global `removed`, never the slot
    /// account itself; for `worker` not any pool account; for `advisor` a pool
    /// account only when it runs a live `worker` profile.
    fn check_senders(
        &self,
        scope: &Scope,
        template: &str,
        slot_account: &str,
        senders: &[String],
        rows: &profiles::Store,
        slot_state: &AppState,
    ) -> Result<Vec<String>, Refuse> {
        if senders.is_empty() {
            return Err(Refuse::invalid("empty_list", "the sender list is empty"));
        }
        if senders.len() > MAX_LIST {
            return Err(Refuse::invalid("invalid_params", "too many senders"));
        }
        let senders = canonical(senders);
        let outside = || {
            Refuse::policy(
                "sender_outside_ceiling",
                "a sender is outside the ceiling the owner set for this template",
            )
        };
        let ceiling = scope.sender_ceiling.get(template);
        let signed_in: Vec<String> = self
            .accounts
            .accounts()
            .iter()
            .filter_map(|account| user_id(&account.id).map(str::to_owned))
            .collect();
        let removed = &slot_state.settings.values.mcp.allowed_senders.removed;
        let slot_user = user_id(slot_account);
        for sender in &senders {
            if sender.is_empty()
                || !ceiling.is_some_and(|list| list.contains(sender))
                || !signed_in.contains(sender)
                || removed.contains(sender)
                || Some(sender.as_str()) == slot_user
            {
                return Err(outside());
            }
            let pool_account = scope
                .pool
                .keys()
                .find(|account| user_id(account) == Some(sender.as_str()));
            if let Some(pool_account) = pool_account {
                let runs_worker = template == "advisor"
                    && rows.profiles().any(|row| {
                        row.is_delegate()
                            && &row.account_id == pool_account
                            && row.delegate_template() == Some("worker")
                    });
                if !runs_worker {
                    return Err(outside());
                }
            }
        }
        Ok(senders)
    }

    /// Rooms inside the account's scope (`room_not_in_scope`) and joined now
    /// (`room_not_joined`): two tokens, so "scope says no" is not confused with
    /// "scope says yes but the account is not there".
    fn check_rooms(
        scope_rooms: &[String],
        state: &AppState,
        rooms: &[String],
        spaces: &[String],
    ) -> Result<AllowedRooms, Refuse> {
        let wanted = AllowedRooms {
            rooms: canonical(rooms),
            spaces: canonical(spaces),
        };
        if wanted.is_empty() {
            return Err(Refuse::invalid("empty_list", "the room list is empty"));
        }
        if !wanted.is_valid() {
            return Err(Refuse::invalid("invalid_params", "not a room id"));
        }
        if wanted
            .rooms
            .iter()
            .chain(&wanted.spaces)
            .any(|id| !scope_rooms.contains(id))
        {
            return Err(Refuse::policy(
                "room_not_in_scope",
                "a room is outside the rooms the owner allowed for this account",
            ));
        }
        let joined = |id: &String| {
            state.rooms.iter().any(|room| &room.room_id == id)
                || state.spaces.iter().any(|space| &space.space_id == id)
        };
        if !wanted.rooms.iter().chain(&wanted.spaces).all(joined) {
            return Err(Refuse::policy(
                "room_not_joined",
                "the account has not joined a room of the list",
            ));
        }
        Ok(wanted)
    }

    async fn create(&self, scope: &Scope, p: CreateParams, journal: &Journal) -> Done {
        journal.set_detail(json!({
            "slot_account": p.slot_account, "template": p.template, "label": p.label,
            "senders": p.senders, "rooms": p.rooms, "spaces": p.spaces,
        }));
        let Some(scope_rooms) = scope.pool.get(&p.slot_account) else {
            return Err(Refuse::policy(
                "account_outside_pool",
                "the account is not in the pool",
            ));
        };
        let Some(slot) = self.account(&p.slot_account) else {
            return Err(Refuse::policy(
                "account_unavailable",
                "the account is not available",
            ));
        };
        let state = slot.connection.snapshot();
        if !state.is_agent_account() {
            return Err(Refuse::policy(
                "not_agent_account",
                "the account is not an agent account",
            ));
        }
        let templates = if scope.templates.is_empty() {
            store::default_templates()
        } else {
            scope.templates.clone()
        };
        let Some(grants) = templates.get(&p.template).copied() else {
            return Err(Refuse::invalid("unknown_template", "no such template"));
        };
        // D17: an owner revoke holds the slot. Read under the writer lock, which
        // the revoke's hold also takes, so it is never stale.
        if scope.held.contains(&p.slot_account) {
            return Err(Refuse::policy(
                "slot_held",
                "the owner revoked this slot; it stays held until the owner releases it",
            ));
        }
        let label = profiles::canonical_label(&p.label);
        if label.is_empty() {
            return Err(Refuse::invalid("invalid_label", "the label is empty"));
        }
        // D17 (#2191): a label revoked by `profile/revoke` or the owner stays
        // blocked until the owner explicitly clears its tombstone.
        if scope.tombstones.contains_key(&label) {
            return Err(Refuse::policy(
                "label_revoked",
                "a profile with this label was revoked; it stays blocked until the owner clears its tombstone",
            ));
        }
        let loaded = self.load_profiles().await?;
        let senders = self.check_senders(
            scope,
            &p.template,
            &p.slot_account,
            &p.senders,
            &loaded.store,
            &state,
        )?;
        let rooms = Self::check_rooms(scope_rooms, &state, &p.rooms, &p.spaces)?;
        // D15, checked and not assumed: the account is joined to nothing the
        // owner did not list, so the room gate has no unlisted room to admit.
        let joined_outside = state
            .rooms
            .iter()
            .map(|room| &room.room_id)
            .chain(state.spaces.iter().map(|space| &space.space_id))
            .any(|id| !scope_rooms.contains(id));
        if joined_outside {
            return Err(Refuse::policy(
                "joined_outside_scope",
                "the account is joined to a room outside its scope rooms",
            ));
        }
        // One live profile per slot, whoever made it. The same key and the same
        // parameters is a replay; anything else is refused.
        if let Some(existing) = loaded
            .store
            .profiles()
            .find(|row| row.account_id == p.slot_account)
        {
            let user = user_id(&p.slot_account).unwrap_or_default();
            let same = existing.is_delegate()
                && existing.label == label
                && existing.delegate_template() == Some(p.template.as_str())
                && existing
                    .delegate_rooms
                    .as_ref()
                    .map(|r| (canonical(&r.rooms), canonical(&r.spaces)))
                    == Some((rooms.rooms.clone(), rooms.spaces.clone()))
                && state
                    .settings
                    .values
                    .agent_accounts
                    .wake_senders_for(user)
                    .map(canonical)
                    == Some(senders.clone());
            if same {
                return Ok((
                    json!({
                        "profile_id": existing.id.as_str(),
                        "socket_path": existing.socket.as_ref().map(|s| s.path.to_string_lossy()),
                        "account_id": p.slot_account,
                    }),
                    After::Nothing,
                ));
            }
            return Err(if existing.is_delegate() && existing.label == label {
                Refuse::conflict(
                    "conflict",
                    "a profile with this label exists with different parameters",
                )
            } else {
                Refuse::policy("slot_in_use", "the slot already has a live profile")
            });
        }
        let socket = self.new_socket(scope)?;
        journal.intent(true).await?;

        // Commit order (§5.3). Step 1: the sender list and a clean wake slate.
        // Restrictive, and harmless if the next step never happens.
        if !reset_account_lists(&slot, Some(senders.clone())).await {
            let _ = reset_account_lists(&slot, None).await;
            return Err(Refuse::unavailable("settings_unavailable"));
        }
        // Step 2: the row, already restricted. The commit point.
        let baseline = match self.accounts.mention_feed(&p.slot_account) {
            Some(feed) => match feed.wait(None, std::time::Duration::ZERO, 1).await {
                Ok(page) => crate::consent::baseline_from_cursor(page.cursor),
                Err(_) => None,
            },
            None => None,
        };
        let created = {
            let data_dir = self.data_dir.clone();
            let (account_id, template, label) =
                (p.slot_account.clone(), p.template.clone(), label.clone());
            let socket = socket.clone();
            tokio::task::spawn_blocking(move || {
                profiles::create_delegate(
                    &data_dir,
                    DelegateSpec {
                        label: &label,
                        account_id: &account_id,
                        grants,
                        template: &template,
                        rooms,
                        socket,
                    },
                    baseline,
                    profiles::now_ms(),
                )
            })
            .await
        };
        let created = match created {
            Ok(Ok(created)) => created,
            Ok(Err(error)) => {
                // No row: the list written in step 1 is an orphan unless another
                // writer made a profile for the slot meanwhile.
                if !matches!(error, ProfileError::SlotInUse) {
                    let _ = reset_account_lists(&slot, None).await;
                }
                return Err(match error {
                    ProfileError::SlotInUse => {
                        Refuse::policy("slot_in_use", "the slot already has a live profile")
                    }
                    _ => Refuse::unavailable("profile_store_unusable"),
                });
            }
            Err(_) => return Err(Refuse::unavailable("profile_store_unusable")),
        };
        Ok((
            json!({
                "profile_id": created.profile_id.as_str(),
                "socket_path": created.socket_path.as_ref().map(|path| path.to_string_lossy()),
                "account_id": p.slot_account,
            }),
            After::Bind {
                id: created.profile_id,
                slot: p.slot_account,
            },
        ))
    }

    /// A fresh socket path under the owner's `socket_root`, checked against
    /// `sun_path` (and the staging path `bind` makes beside it).
    fn new_socket(&self, scope: &Scope) -> Result<crate::ProfileSocket, Refuse> {
        let dir = scope.socket_dir();
        let mut bytes = [0u8; 6];
        crate::endpoint::fill_random(&mut bytes)
            .map_err(|_| Refuse::unavailable("socket_unavailable"))?;
        let name: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let path = dir.join(format!("d-{name}.sock"));
        let staging = dir.join(".koushi-sock-XXXXXX").join("s");
        if path.as_os_str().len().max(staging.as_os_str().len()) >= super::SUN_PATH_LIMIT {
            return Err(Refuse::invalid(
                "socket_path_too_long",
                "the owner's socket directory is too long for a socket path",
            ));
        }
        store::ensure_private_dir(&dir).map_err(|_| Refuse::unavailable("socket_unavailable"))?;
        Ok(crate::ProfileSocket {
            path,
            group: scope.socket_group,
        })
    }

    async fn set_senders(&self, scope: &Scope, p: SetSendersParams, journal: &Journal) -> Done {
        journal.set_detail(json!({"profile_id": p.profile_id, "senders": p.senders}));
        let row = self.delegate_row(&p.profile_id).await?;
        journal.set_detail(json!({
            "profile_id": p.profile_id, "label": row.label, "senders": p.senders,
        }));
        let slot = self.live_slot(scope, &row)?;
        let state = slot.connection.snapshot();
        let loaded = self.load_profiles().await?;
        let template = row.delegate_template().unwrap_or("worker").to_owned();
        let senders = self.check_senders(
            scope,
            &template,
            &row.account_id,
            &p.senders,
            &loaded.store,
            &state,
        )?;
        journal.intent(true).await?;
        let user = user_id(&row.account_id).unwrap_or_default().to_owned();
        let applied = submit(
            &slot,
            SettingsPatch {
                agent_wake_senders: Some(AgentWakeSendersPatch {
                    user_id: user,
                    senders: Some(senders),
                }),
                ..patch()
            },
        )
        .await;
        if !applied {
            return Err(Refuse::unavailable("settings_unavailable"));
        }
        Ok((json!({"profile_id": p.profile_id}), After::Refresh))
    }

    /// The row's account, still in the pool and still an agent account.
    fn live_slot(&self, scope: &Scope, row: &profiles::Profile) -> Result<BridgeAccount, Refuse> {
        if !scope.pool.contains_key(&row.account_id) {
            return Err(Refuse::policy(
                "account_outside_pool",
                "the account is not in the pool",
            ));
        }
        let slot = self
            .account(&row.account_id)
            .ok_or_else(|| Refuse::policy("account_unavailable", "the account is not available"))?;
        if !slot.connection.snapshot().is_agent_account() {
            return Err(Refuse::policy(
                "not_agent_account",
                "the account is not an agent account",
            ));
        }
        Ok(slot)
    }

    async fn set_rooms(&self, scope: &Scope, p: SetRoomsParams, journal: &Journal) -> Done {
        journal.set_detail(json!({
            "profile_id": p.profile_id, "rooms": p.rooms, "spaces": p.spaces,
        }));
        let row = self.delegate_row(&p.profile_id).await?;
        let slot = self.live_slot(scope, &row)?;
        let scope_rooms = scope.pool.get(&row.account_id).cloned().unwrap_or_default();
        let rooms = Self::check_rooms(
            &scope_rooms,
            &slot.connection.snapshot(),
            &p.rooms,
            &p.spaces,
        )?;
        journal.intent(true).await?;
        let stored = rooms.clone();
        let data_dir = self.data_dir.clone();
        let id = row.id.clone();
        tokio::task::spawn_blocking(move || profiles::set_delegate_rooms(&data_dir, &id, &stored))
            .await
            .map_err(|_| Refuse::unavailable("profile_store_unusable"))?
            .map_err(|_| Refuse::unavailable("profile_store_unusable"))?;
        Ok((json!({"profile_id": p.profile_id}), After::Refresh))
    }

    async fn set_wake(&self, scope: &Scope, p: SetWakeParams, journal: &Journal) -> Done {
        journal.set_detail(json!({
            "profile_id": p.profile_id, "room_id": p.room_id, "policy": p.policy,
        }));
        // `all` widens relative to the default, so it is the owner's alone.
        let policy = match p.policy.as_str() {
            "none" => RoomWakePolicy::None,
            "mentions" => RoomWakePolicy::Mentions,
            "all" => {
                return Err(Refuse::policy(
                    "policy_not_allowed",
                    "this wake policy can only be set by the owner",
                ));
            }
            _ => return Err(Refuse::invalid("invalid_params", "unknown wake policy")),
        };
        let row = self.delegate_row(&p.profile_id).await?;
        let slot = self.live_slot(scope, &row)?;
        let state = slot.connection.snapshot();
        let own = row.delegate_gate().unwrap_or_default();
        if !own.permits(&p.room_id, &state.spaces) {
            return Err(Refuse::policy(
                "room_not_in_scope",
                "the room is not one of this profile's rooms",
            ));
        }
        let user = user_id(&row.account_id).unwrap_or_default();
        let built =
            crate::room_wake::validated_patch(&state, user, &p.room_id, policy).map_err(|_| {
                Refuse::policy("room_not_joined", "the account has not joined the room")
            })?;
        journal.intent(true).await?;
        if !submit(&slot, built).await {
            return Err(Refuse::unavailable("settings_unavailable"));
        }
        Ok((json!({"profile_id": p.profile_id}), After::Refresh))
    }

    async fn revoke(&self, p: RevokeParams, journal: &Journal) -> Done {
        journal.set_detail(json!({"profile_id": p.profile_id}));
        // Idempotent, and the same for an unknown id and an owner-made row: the
        // surface never confirms that a foreign row exists.
        let Ok(row) = self.delegate_row(&p.profile_id).await else {
            return Ok((json!({"revoked": false}), After::Nothing));
        };
        journal.set_detail(json!({"profile_id": p.profile_id, "label": row.label}));
        // Revoke is the emergency action: a line that cannot be written is
        // reported loudly, and the revoke still happens.
        journal.intent(false).await?;
        // D17 (#2191): write the label tombstone before removing the profile
        // row so the same label cannot be recreated afterwards; an unwritable
        // scope never stops the emergency revoke, but the partial failure is
        // audited, recorded in diagnostics, and reported in the reply.
        let canonical_label = profiles::canonical_label(&row.label);
        let tombstone = store::RevocationTombstone {
            label: canonical_label.clone(),
            slot_account: row.account_id.clone(),
            profile_id: row.id.as_str().to_owned(),
            revoked_by: "delegate".to_owned(),
            revoked_at_ms: self.broker.owner_now_ms(),
        };
        let data_dir = self.data_dir.clone();
        let wrote_tombstone =
            tokio::task::spawn_blocking(move || store::record_tombstone(&data_dir, tombstone))
                .await
                .is_ok_and(|result| result.is_ok());
        if !wrote_tombstone {
            super::record("tombstone_unwritable");
            journal.set_detail(json!({
                "profile_id": p.profile_id,
                "label": canonical_label,
                "tombstone_written": false,
            }));
            journal.note(Outcome::Failed, "tombstone_unwritable").await;
        }
        let removed = self
            .broker
            .revoke_delegate_unlocked(&row.id)
            .await
            .map_err(|_| Refuse::unavailable("profile_store_unusable"))?;
        if let Some(slot) = self.account(&row.account_id) {
            let _ = reset_account_lists(&slot, None).await;
        }
        Ok((
            json!({"revoked": removed, "tombstone_written": wrote_tombstone}),
            After::Revoked,
        ))
    }
}
