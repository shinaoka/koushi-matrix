//! What the owner stores for the surface: `scope.json` (the switch, the pool,
//! the templates) and the delegate credential (a SHA-256 verifier row, and the
//! secret written once to a `0600` file).
//!
//! `scope.json` fails closed like `profiles.json`: missing, malformed or from a
//! newer schema grants nothing, and is never overwritten by an enable.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ProfileGrants;
use crate::endpoint;

const SCHEMA: u64 = 1;
const SCOPE_NAME: &str = "scope.json";
const CREDENTIAL_NAME: &str = "delegate.json";
const SECRET_NAME: &str = "delegate.secret";
const ID_PREFIX: &str = "dlg_";
pub(super) const SOCKET_NAME: &str = "owner.sock";
/// How long the previous credential stays valid after a rotation (#2191).
pub(crate) const ROTATION_OVERLAP_MS: u64 = 60_000;

/// A label blocked from recreation after `profile/revoke` or an owner revoke (D17).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct RevocationTombstone {
    pub(crate) label: String,
    pub(crate) slot_account: String,
    pub(crate) profile_id: String,
    pub(crate) revoked_by: String,
    pub(crate) revoked_at_ms: u64,
}

/// What the owner decides before the surface may be switched on.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OwnerSurfaceConfig {
    /// The agent accounts the dispatcher may use, and per account the rooms
    /// the owner says it is joined to. `status` reports both this and what
    /// the account actually has joined.
    pub pool: BTreeMap<String, Vec<String>>,
    /// Grant templates by name. Empty means `worker` and `advisor`, `read` only.
    pub templates: BTreeMap<String, ProfileGrants>,
    /// Where `owner.sock`, the secret and the audit live. Default
    /// `<data_dir>/mcp/owner`.
    pub owner_dir: Option<PathBuf>,
    /// Uids other than the app's own that may connect.
    pub allowed_peer_uids: Vec<u32>,
    /// Who may wake a created profile, **per template** (`worker`, `advisor`):
    /// user ids. The check is made live at every `create` and `set_senders`
    /// (signed in, not in the owner's `removed`); this is only the ceiling.
    pub sender_ceiling: BTreeMap<String, Vec<String>>,
    /// Where the sockets of created profiles are made (default
    /// `<owner_dir>/sockets`) and the group that may open them.
    pub socket_root: Option<PathBuf>,
    pub socket_group: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
struct GrantsFile {
    #[serde(default)]
    read: bool,
    #[serde(default)]
    send: bool,
    #[serde(default)]
    attachments: bool,
    #[serde(default)]
    message_actions: bool,
    #[serde(default)]
    draft: bool,
}

impl From<ProfileGrants> for GrantsFile {
    fn from(grants: ProfileGrants) -> Self {
        Self {
            read: grants.read,
            send: grants.send,
            attachments: grants.attachments,
            message_actions: grants.message_actions,
            draft: grants.draft,
        }
    }
}

impl From<&GrantsFile> for ProfileGrants {
    fn from(grants: &GrantsFile) -> Self {
        Self {
            read: grants.read,
            send: grants.send,
            attachments: grants.attachments,
            message_actions: grants.message_actions,
            draft: grants.draft,
        }
    }
}

#[derive(Deserialize, Serialize)]
struct ScopeFile {
    schema: u64,
    enabled: bool,
    pool: BTreeMap<String, Vec<String>>,
    templates: BTreeMap<String, GrantsFile>,
    owner_dir: PathBuf,
    allowed_peer_uids: Vec<u32>,
    #[serde(default)]
    sender_ceiling: BTreeMap<String, Vec<String>>,
    /// Slots held after an owner revoke (D17).
    #[serde(default)]
    held: BTreeSet<String>,
    /// Labels blocked from recreation after a revoke (D17, #2191), keyed by
    /// canonical label.
    #[serde(default)]
    tombstones: BTreeMap<String, RevocationTombstone>,
    #[serde(default)]
    socket_root: Option<PathBuf>,
    #[serde(default)]
    socket_group: Option<u32>,
}

/// The stored scope.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Scope {
    pub(crate) enabled: bool,
    pub(crate) pool: BTreeMap<String, Vec<String>>,
    pub(crate) templates: BTreeMap<String, ProfileGrants>,
    pub(crate) owner_dir: PathBuf,
    pub(crate) allowed_peer_uids: Vec<u32>,
    pub(crate) sender_ceiling: BTreeMap<String, Vec<String>>,
    /// Pool accounts the owner revoked a dispatcher profile of: `create` is
    /// refused for them until the owner releases the slot.
    pub(crate) held: BTreeSet<String>,
    /// Revoked labels that cannot be recreated until the owner explicitly
    /// clears them (D17, #2191).
    pub(crate) tombstones: BTreeMap<String, RevocationTombstone>,
    pub(crate) socket_root: Option<PathBuf>,
    pub(crate) socket_group: Option<u32>,
}

impl Scope {
    /// Where created profiles' sockets are made.
    pub(crate) fn socket_dir(&self) -> PathBuf {
        self.socket_root
            .clone()
            .unwrap_or_else(|| self.owner_dir.join("sockets"))
    }
}

pub(crate) enum ScopeLoad {
    Missing,
    Ok(Box<Scope>),
    /// Unreadable, malformed or newer than this build: grants nothing and is
    /// not overwritten.
    Unusable,
}

/// `read`-only `worker` and `advisor`: until the owner raises them an agent
/// can read and wake but not send.
pub(crate) fn default_templates() -> BTreeMap<String, ProfileGrants> {
    ["worker", "advisor"]
        .into_iter()
        .map(|name| {
            (
                name.to_owned(),
                ProfileGrants {
                    read: true,
                    ..ProfileGrants::default()
                },
            )
        })
        .collect()
}

pub(crate) fn scope_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("mcp").join("owner")
}

fn scope_path(data_dir: &Path) -> PathBuf {
    scope_dir(data_dir).join(SCOPE_NAME)
}

pub(crate) fn load_scope(data_dir: &Path) -> ScopeLoad {
    let bytes = match std::fs::read(scope_path(data_dir)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return ScopeLoad::Missing,
        Err(_) => return ScopeLoad::Unusable,
    };
    match serde_json::from_slice::<ScopeFile>(&bytes) {
        Ok(file) if file.schema == SCHEMA && file.owner_dir.is_absolute() => {
            ScopeLoad::Ok(Box::new(Scope {
                enabled: file.enabled,
                pool: file.pool,
                templates: file
                    .templates
                    .iter()
                    .map(|(name, grants)| (name.clone(), grants.into()))
                    .collect(),
                owner_dir: file.owner_dir,
                allowed_peer_uids: file.allowed_peer_uids,
                sender_ceiling: file.sender_ceiling,
                held: file.held,
                tombstones: file.tombstones,
                socket_root: file.socket_root,
                socket_group: file.socket_group,
            }))
        }
        _ => ScopeLoad::Unusable,
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let directory = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    // `tempfile` creates the file 0600.
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

pub(crate) fn write_scope(data_dir: &Path, scope: &Scope) -> std::io::Result<()> {
    let file = ScopeFile {
        schema: SCHEMA,
        enabled: scope.enabled,
        pool: scope.pool.clone(),
        templates: scope
            .templates
            .iter()
            .map(|(name, grants)| (name.clone(), (*grants).into()))
            .collect(),
        owner_dir: scope.owner_dir.clone(),
        allowed_peer_uids: scope.allowed_peer_uids.clone(),
        sender_ceiling: scope.sender_ceiling.clone(),
        held: scope.held.clone(),
        tombstones: scope.tombstones.clone(),
        socket_root: scope.socket_root.clone(),
        socket_group: scope.socket_group,
    };
    let mut bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    write_private(&scope_path(data_dir), &bytes)
}

/// Creates a directory the owner alone can enter.
pub(crate) fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

pub(super) fn digest_hex(secret: &str) -> String {
    Sha256::digest(secret.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn credential_path(owner_dir: &Path) -> PathBuf {
    owner_dir.join(CREDENTIAL_NAME)
}

pub(crate) fn secret_path(owner_dir: &Path) -> PathBuf {
    owner_dir.join(SECRET_NAME)
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct PreviousCredential {
    credential_id: String,
    secret_verifier: String,
    expires_at_ms: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct CredentialFile {
    schema: u64,
    credential_id: String,
    secret_verifier: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<PreviousCredential>,
}

fn load_credential(owner_dir: &Path) -> Option<CredentialFile> {
    let file: CredentialFile =
        serde_json::from_slice(&std::fs::read(credential_path(owner_dir)).ok()?).ok()?;
    (file.schema == SCHEMA && !file.credential_id.is_empty() && !file.secret_verifier.is_empty())
        .then_some(file)
}

fn generate_credential() -> std::io::Result<(String, String)> {
    let mut id_bytes = [0u8; 16];
    let mut secret_bytes = [0u8; 32];
    endpoint::fill_random(&mut id_bytes)?;
    endpoint::fill_random(&mut secret_bytes)?;
    let id = format!(
        "{ID_PREFIX}{}",
        id_bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let secret = endpoint::base64url(&secret_bytes);
    Ok((id, secret))
}

fn write_credential_file(owner_dir: &Path, file: &CredentialFile) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(file).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    write_private(&credential_path(owner_dir), &bytes)
}

/// The credential's id, creating it when there is none. The secret is written
/// once, to a `0600` file made with `O_EXCL`; a credential that already exists
/// is kept (the owner re-enabling is not a rotation).
pub(crate) fn ensure_credential(owner_dir: &Path) -> std::io::Result<String> {
    if let Some(existing) = load_credential(owner_dir) {
        return Ok(existing.credential_id);
    }
    let (id, secret) = generate_credential()?;
    // A secret file with no verifier row authenticates nothing; replace it.
    let _ = std::fs::remove_file(secret_path(owner_dir));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(secret_path(owner_dir))?;
    file.write_all(format!("{secret}\n").as_bytes())?;
    file.sync_all()?;
    let row = CredentialFile {
        schema: SCHEMA,
        credential_id: id.clone(),
        secret_verifier: digest_hex(&secret),
        previous: None,
    };
    write_credential_file(owner_dir, &row)?;
    Ok(id)
}

/// The current (newest) credential id in force.
pub(crate) fn current_id(owner_dir: &Path) -> Option<String> {
    load_credential(owner_dir).map(|file| file.credential_id)
}

/// Validates `id` at `now_ms` and returns the canonical rate-limit budget key
/// (the current credential id) when accepted: either `id` is the current
/// credential or the immediately-previous one inside its 60 s overlap window
/// (#2191). Mapping both to the current id ensures the old and new credentials
/// share one 60 requests/minute budget during the overlap.
pub(crate) fn credential_budget_key_at(owner_dir: &Path, id: &str, now_ms: u64) -> Option<String> {
    let file = load_credential(owner_dir)?;
    let cur = endpoint::constant_time_eq(file.credential_id.as_bytes(), id.as_bytes());
    let prev = file.previous.as_ref().is_some_and(|previous| {
        now_ms < previous.expires_at_ms
            && endpoint::constant_time_eq(previous.credential_id.as_bytes(), id.as_bytes())
    });
    (cur || prev).then_some(file.credential_id)
}

/// Whether `id` is still accepted at `now_ms`: either the current credential or
/// the immediately-previous one inside its 60 s overlap window (#2191).
#[cfg(test)]
pub(crate) fn is_credential_valid_at(owner_dir: &Path, id: &str, now_ms: u64) -> bool {
    credential_budget_key_at(owner_dir, id, now_ms).is_some()
}

/// Replaces the credential (owner path) with an overlap window (#2191):
/// `delegate.json` is written first (via atomic rename) with the new verifier
/// as current and the previous verifier retained until `now_ms + overlap_ms`,
/// then `delegate.secret` is replaced (via atomic rename). Writing the verifier
/// file first closes the crash/read window: a dispatcher reading `delegate.secret`
/// between the two writes still gets the old secret (valid via `previous`), and
/// can never observe a new secret whose verifier is not yet on disk. If writing
/// `delegate.secret` fails, `delegate.json` is rolled back on a best-effort
/// basis. Returns `(old_id, new_id)`.
pub(crate) fn rotate_credential_at(
    owner_dir: &Path,
    now_ms: u64,
    overlap_ms: u64,
) -> std::io::Result<(Option<String>, String)> {
    let old = load_credential(owner_dir);
    let (new_id, new_secret) = generate_credential()?;
    let previous = old
        .as_ref()
        .filter(|_| overlap_ms > 0)
        .map(|prev| PreviousCredential {
            credential_id: prev.credential_id.clone(),
            secret_verifier: prev.secret_verifier.clone(),
            expires_at_ms: now_ms.saturating_add(overlap_ms),
        });
    let row = CredentialFile {
        schema: SCHEMA,
        credential_id: new_id.clone(),
        secret_verifier: digest_hex(&new_secret),
        previous,
    };
    write_credential_file(owner_dir, &row)?;
    if let Err(error) = write_private(
        &secret_path(owner_dir),
        format!("{new_secret}\n").as_bytes(),
    ) {
        if let Some(prev) = old.as_ref() {
            let _ = write_credential_file(owner_dir, prev);
        }
        return Err(error);
    }
    Ok((old.map(|prev| prev.credential_id), new_id))
}

/// Drops an expired `previous` verifier from `delegate.json` once its overlap
/// window has elapsed.
pub(crate) fn prune_expired_previous(owner_dir: &Path, now_ms: u64) -> std::io::Result<bool> {
    let Some(mut file) = load_credential(owner_dir) else {
        return Ok(false);
    };
    let expired = file
        .previous
        .as_ref()
        .is_some_and(|prev| now_ms >= prev.expires_at_ms);
    if !expired {
        return Ok(false);
    }
    file.previous = None;
    write_credential_file(owner_dir, &file)?;
    Ok(true)
}

/// Deletes the credential row and the secret file (owner path). The caller
/// has switched the surface off.
pub(crate) fn remove_credential(owner_dir: &Path) -> std::io::Result<()> {
    for path in [credential_path(owner_dir), secret_path(owner_dir)] {
        match std::fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Holds or releases a slot in `scope.json` (owner path, under the broker's
/// writer lock). A missing or unusable scope is not written.
pub(crate) fn set_held(data_dir: &Path, account_id: &str, held: bool) -> std::io::Result<bool> {
    let ScopeLoad::Ok(mut scope) = load_scope(data_dir) else {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    };
    let changed = if held {
        scope.held.insert(account_id.to_owned())
    } else {
        scope.held.remove(account_id)
    };
    if changed {
        write_scope(data_dir, &scope)?;
    }
    Ok(changed)
}

/// Records a label revocation tombstone in `scope.json` (under the broker's
/// writer lock, D17/#2191).
pub(crate) fn record_tombstone(
    data_dir: &Path,
    tombstone: RevocationTombstone,
) -> std::io::Result<()> {
    let ScopeLoad::Ok(mut scope) = load_scope(data_dir) else {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    };
    scope.tombstones.insert(tombstone.label.clone(), tombstone);
    write_scope(data_dir, &scope)
}

/// Atomically holds `account_id` and records a revocation tombstone for its
/// revoked delegate profile's label (owner path, D17/#2191).
pub(crate) fn hold_and_tombstone(
    data_dir: &Path,
    account_id: &str,
    tombstone: RevocationTombstone,
) -> std::io::Result<bool> {
    let ScopeLoad::Ok(mut scope) = load_scope(data_dir) else {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    };
    let held_added = scope.held.insert(account_id.to_owned());
    scope.tombstones.insert(tombstone.label.clone(), tombstone);
    write_scope(data_dir, &scope)?;
    Ok(held_added)
}

/// Removes a label tombstone from `scope.json` (owner-only path, under the
/// broker's writer lock, D17/#2191). Returns whether a tombstone existed.
pub(crate) fn clear_tombstone(data_dir: &Path, label: &str) -> std::io::Result<bool> {
    let ScopeLoad::Ok(mut scope) = load_scope(data_dir) else {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    };
    let removed = scope.tombstones.remove(label).is_some();
    if removed {
        write_scope(data_dir, &scope)?;
    }
    Ok(removed)
}

/// Verifies a presented id and secret in constant time against the stored
/// verifier (and, during its 60 s overlap window, the previous verifier; a
/// fixed dummy when absent), so neither the result nor its timing says which
/// half was wrong or whether a credential exists. Returns the credential id on
/// success.
pub(crate) fn authenticate_at(
    owner_dir: &Path,
    id: &str,
    secret: &str,
    now_ms: u64,
) -> Option<String> {
    let dummy = digest_hex("koushi owner surface verifier: no such credential");
    let presented = digest_hex(secret);
    let file = load_credential(owner_dir);

    let cur_verifier = file
        .as_ref()
        .map_or(dummy.as_str(), |row| row.secret_verifier.as_str());
    let cur_secret_ok = endpoint::constant_time_eq(presented.as_bytes(), cur_verifier.as_bytes());
    let cur_id_ok = file
        .as_ref()
        .is_some_and(|row| endpoint::constant_time_eq(row.credential_id.as_bytes(), id.as_bytes()));

    let active_prev = file
        .as_ref()
        .and_then(|row| row.previous.as_ref())
        .filter(|prev| now_ms < prev.expires_at_ms);
    let prev_verifier = active_prev.map_or(dummy.as_str(), |prev| prev.secret_verifier.as_str());
    let prev_secret_ok = endpoint::constant_time_eq(presented.as_bytes(), prev_verifier.as_bytes());
    let prev_id_ok = active_prev.is_some_and(|prev| {
        endpoint::constant_time_eq(prev.credential_id.as_bytes(), id.as_bytes())
    });

    let matched = (cur_secret_ok & cur_id_ok) | (prev_secret_ok & prev_id_ok);
    matched.then(|| id.to_owned())
}

/// Verifies a presented id and secret against the wall clock.
#[cfg(test)]
pub(crate) fn authenticate(owner_dir: &Path, id: &str, secret: &str) -> Option<String> {
    authenticate_at(owner_dir, id, secret, crate::profiles::now_ms())
}
